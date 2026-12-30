//! Learned heads-up flop leaf values (the pooled value-net, feature #14).
//!
//! A small MLP trained on exact flop solves (`tools/datagen/gonogo.py`)
//! predicts, for a heads-up flop leaf, how far each class's solved value is
//! from the balanced realization model's value. The file format and the
//! feature layout are defined in `tools/datagen/leafnet_io.py`; this module
//! reads the same file and computes the same features, so a net trained in
//! numpy gives the same numbers here.
//!
//! A file can hold several nets (an ensemble: header key "ensemble" lists
//! each member's layer sizes, and the members follow back to back). Its
//! output is the mean of the members' outputs. Nets trained the same way
//! from different seeds disagree at a solve's leaves by about as much as
//! they improve on each other, and their mean is steadier and scores better.
//!
//! Two input layouts. The first is the 686 inputs of [`LeafNet::features`].
//! The second ("near zero", 1,024 inputs) adds one input per class and
//! player after them: `exp(-weight / NEAR_ZERO_TAU)`, 1 for a hand the range
//! does not hold and close to 0 from a tenth of the range's most played hand
//! up. A preflop solve reads the net hardest exactly there, at hands it does
//! not play yet, and a weight on a linear scale cannot tell such a hand from
//! one that is played a little. A net's first layer says which layout it
//! was trained with, and the loader builds the extra inputs itself, so every
//! caller hands over the same 686.
//!
//! Dead weight. Training with weight decay shrinks the units a net does not
//! use toward zero without ever reaching it. A processor multiplies those
//! subnormal weights on a slow path. Both the heads-up and the three-player
//! loader set them to zero and take out hidden units that then cannot
//! change an output ([`Member::tidy`]). The shipped nets have had this done
//! already by `tools/datagen/tidy_leafnet.py`.
use std::cmp::Ordering;
use std::path::Path;
use std::sync::OnceLock;

use super::{equity::NUM_CLASSES, leaf_total::TotalRule};

const MAGIC: &[u8; 8] = b"GTOLEAF1";
/// Pot types in the one-hot order the net was trained with.
pub const POT_TYPES: [&str; 4] = ["limped", "srp", "3bet", "4bet"];
const META: usize = 10;
/// Inputs of the first layout, which is also what [`LeafNet::features`] returns.
pub(crate) const INPUTS: usize = 4 * NUM_CLASSES + META;
/// Inputs of the "near zero" layout: the first layout, then one more per class and player.
pub(crate) const INPUTS_NEAR_ZERO: usize = INPUTS + 2 * NUM_CLASSES;
/// Scale of the "near zero" inputs, `exp(-weight / NEAR_ZERO_TAU)`, on range
/// weights whose largest is 1. The same constant as `leafnet_io.NEAR_ZERO_TAU`.
pub const NEAR_ZERO_TAU: f32 = 0.02;

pub(super) struct Layer {
    pub(super) rows: usize,
    pub(super) cols: usize,
    /// Row-major, input-major: `w[i * cols + j]` links input i to output j.
    pub(super) w: Vec<f32>,
    pub(super) b: Vec<f32>,
    /// `w` in the order the processor reads it, made when it is first needed.
    strips: OnceLock<Vec<Strip>>,
}

/// Read-only view of one tidied MLP layer (for GPU upload).
#[cfg(feature = "card")]
pub(crate) struct LayerRef<'a> {
    pub rows: usize,
    pub cols: usize,
    pub w: &'a [f32],
    pub b: &'a [f32],
}

/// Read-only view of one ensemble member (for GPU upload).
#[cfg(feature = "card")]
pub(crate) struct MemberRef<'a> {
    pub mu: &'a [f32],
    pub sd: &'a [f32],
    pub layers: Vec<LayerRef<'a>>,
}

/// One net: input normalization and a Linear/ReLU stack.
pub(super) struct Member {
    pub(super) mu: Vec<f32>,
    pub(super) sd: Vec<f32>,
    pub(super) layers: Vec<Layer>,
}

/// A loaded leaf-value net (one member) or ensemble (the mean of several).
pub struct LeafNet {
    pub header: serde_json::Value,
    /// The header's "total_rule", if the file carries one (leaf_total.rs).
    pub total_rule: Option<TotalRule>,
    members: Vec<Member>,
}

/// One heads-up flop leaf, out of position first.
pub struct LeafSpot<'a> {
    /// Per-class range weights (any scale; normalized so the largest is 1).
    pub range: [&'a [f32]; 2],
    /// The balanced model's per-class values, as a fraction of the pot.
    pub balanced: [&'a [f32]; 2],
    pub pot_bb: f64,
    /// Effective stack behind at the flop.
    pub stack_bb: f64,
    /// Rake as a fraction (0.05 = 5%) and its cap in bb (0 = none).
    pub rake_frac: f64,
    pub rake_cap_bb: f64,
    /// Index into [`POT_TYPES`].
    pub pot_type: usize,
}

/// Pot type of a flop reached after `raises` preflop raises.
pub fn pot_type_for_raises(raises: u8) -> usize {
    (raises as usize).min(3)
}

impl LeafNet {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut net = Self::parse(bytes)?;
        net.members.iter_mut().for_each(Member::tidy);
        Ok(net)
    }

    /// The file as it is written, dead weight included.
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
        let sizes_of = |v: &serde_json::Value| -> Result<Vec<usize>, String> {
            let sizes: Vec<usize> = v
                .as_array()
                .ok_or("leaf net header has no sizes")?
                .iter()
                .map(|v| v.as_u64().map(|x| x as usize))
                .collect::<Option<_>>()
                .ok_or("leaf net sizes must be integers")?;
            let known = sizes
                .first()
                .is_some_and(|&n| n == INPUTS || n == INPUTS_NEAR_ZERO);
            if sizes.len() < 2
                || !known
                || *sizes.last().unwrap() != 2 * NUM_CLASSES
                || sizes.contains(&0)
            {
                return Err(format!(
                    "leaf net sizes {sizes:?} do not match the feature layout"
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
        let vals: Vec<f32> = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let mut pos = 0usize;
        let mut take = |n: usize| -> Result<Vec<f32>, String> {
            let out = vals
                .get(pos..pos + n)
                .ok_or("leaf net data is truncated")?
                .to_vec();
            pos += n;
            Ok(out)
        };
        let mut members = Vec::new();
        for sizes in &all_sizes {
            let mu = take(sizes[0])?;
            let sd = take(sizes[0])?;
            let mut layers = Vec::new();
            for win in sizes.windows(2) {
                let (rows, cols) = (win[0], win[1]);
                layers.push(Layer::new(rows, take(rows * cols)?, take(cols)?));
            }
            if sd
                .iter()
                .any(|&s| s.partial_cmp(&0.0) != Some(Ordering::Greater))
            {
                return Err("leaf net has invalid numbers".into());
            }
            members.push(Member { mu, sd, layers });
        }
        if pos != vals.len() {
            return Err(format!(
                "leaf net has {} unexpected trailing values",
                vals.len() - pos
            ));
        }
        if vals.iter().any(|v| !v.is_finite()) {
            return Err("leaf net has invalid numbers".into());
        }
        let total_rule =
            TotalRule::from_header(&header).map_err(|e| format!("leaf net header: {e}"))?;
        Ok(LeafNet {
            header,
            total_rule,
            members,
        })
    }

    /// How many nets the file holds (1 unless it is an ensemble).
    pub fn members(&self) -> usize {
        self.members.len()
    }

    /// Read-only views of the tidied members and their layers (for GPU inference).
    #[cfg(feature = "card")]
    pub(crate) fn member_refs(&self) -> Vec<MemberRef<'_>> {
        self.members.iter().map(Member::as_ref).collect()
    }

    /// Each member's layer sizes as it runs, inputs first: the file's sizes
    /// (the header's "sizes" / "ensemble") less the hidden units that do no
    /// work.
    pub fn working_sizes(&self) -> Vec<Vec<usize>> {
        self.members.iter().map(Member::sizes).collect()
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let p = path.as_ref();
        let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Self::from_bytes(&bytes).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A shipped net's file under cache/.
    fn load_shipped(file: &str) -> Result<Self, String> {
        Self::load(crate::files::shipped(&format!("cache/{file}")))
    }

    /// `LEAF_NET`, else the first shipped net (v1) under cache/: the net of
    /// a game that names none.
    pub fn load_default() -> Result<Self, String> {
        if let Ok(p) = std::env::var("LEAF_NET") {
            return Self::load(p);
        }
        Self::load_shipped("leaf_net_v1.bin")
    }

    /// The net a game names (`PreflopConfig::leaf_net`): None or "v1" is
    /// [`Self::load_default`]; "v4" is the net a new Preflop Lab game uses,
    /// "v3" and "v2" the ones before it;
    /// "SNAPSHOT/RUN" is a net the leaf-net harness kept (see
    /// leafnet_catalog.rs).
    pub fn load_named(name: Option<&str>) -> Result<Self, String> {
        use super::leafnet_catalog::{research_net_path, shipped, SHIPPED};
        match name {
            None | Some("") | Some(SHIPPED) => Self::load_default(),
            Some(n) => match shipped(n) {
                Some(net) => Self::load_shipped(net.file),
                None => Self::load(research_net_path(n)?),
            },
        }
    }

    /// The file bytes (tests). The header is written as it was read, so this is for nets that
    /// lost no unit when they were loaded.
    #[cfg(test)]
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let blob = serde_json::to_vec(&self.header).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend((blob.len() as u32).to_le_bytes());
        bytes.extend(&blob);
        for m in &self.members {
            for v in m.values() {
                bytes.extend(v.to_le_bytes());
            }
        }
        bytes
    }

    /// The mean of several nets, as one ensemble (tests).
    #[cfg(test)]
    pub(crate) fn ensemble(nets: Vec<LeafNet>) -> LeafNet {
        let members: Vec<Member> = nets.into_iter().flat_map(|n| n.members).collect();
        let sizes: Vec<_> = members.iter().map(Member::sizes).collect();
        LeafNet {
            header: serde_json::json!({"sizes": sizes[0], "ensemble": sizes}),
            total_rule: None,
            members,
        }
    }

    /// The input vector, exactly as tools/datagen/gonogo.py builds it. A
    /// net of the "near zero" layout takes the same vector and adds its
    /// extra inputs itself.
    pub fn features(spot: &LeafSpot) -> Vec<f32> {
        let mut x = Vec::with_capacity(INPUTS);
        for r in spot.range {
            let max = r.iter().cloned().fold(0f32, f32::max);
            let scale = if max > 0.0 { 1.0 / max } else { 0.0 };
            x.extend(r.iter().map(|w| w * scale));
        }
        for b in spot.balanced {
            x.extend_from_slice(b);
        }
        let (pot, stack) = (spot.pot_bb, spot.stack_bb);
        let meta = [
            pot.ln(),
            stack.ln(),
            (stack / pot).ln(),
            10.0 * spot.rake_frac,
            spot.rake_cap_bb / pot,
            if spot.rake_frac > 0.0 { 1.0 } else { 0.0 },
        ];
        x.extend(meta.iter().map(|&v| v as f32));
        for t in 0..POT_TYPES.len() {
            x.push(if t == spot.pot_type { 1.0 } else { 0.0 });
        }
        x
    }

    /// Raw net output for one input vector: solved minus balanced, oop then ip.
    pub fn residual(&self, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), INPUTS);
        self.residual_batch(x)
    }

    /// `residual` for many inputs at once (`xs` holds them back to back).
    /// The weights are read once per batch instead of once per input, which
    /// is several times faster for the thousands of leaves of a big preflop
    /// tree. Same numbers as calling `residual` on each input.
    pub fn residual_batch(&self, xs: &[f32]) -> Vec<f32> {
        assert!(
            xs.len().is_multiple_of(INPUTS),
            "leaf net batch length {} is not a multiple of {INPUTS}",
            xs.len()
        );
        if xs.is_empty() {
            return Vec::new();
        }
        let of = |xs: &[f32], each| mean_of(self.members.iter().map(|m| m.outputs(xs, each)));
        if self.members.iter().all(|m| m.mu.len() == INPUTS) {
            return of(xs, INPUTS);
        }
        // the "near zero" inputs of each sample after its others; a net trained without
        // them does not read so far
        let mut all = Vec::with_capacity(xs.len() / INPUTS * INPUTS_NEAR_ZERO);
        for x in xs.as_chunks::<INPUTS>().0 {
            all.extend_from_slice(x);
            let weights = x[..INPUTS_NEAR_ZERO - INPUTS].iter();
            all.extend(weights.map(|w| (-w.clamp(0.0, 1.0) / NEAR_ZERO_TAU).exp()));
        }
        of(&all, INPUTS_NEAR_ZERO)
    }

    /// Predicted per-class values (fraction of the pot), out of position first.
    pub fn values(&self, spot: &LeafSpot) -> [Vec<f32>; 2] {
        let r = self.residual(&Self::features(spot));
        let mut out = [spot.balanced[0].to_vec(), spot.balanced[1].to_vec()];
        for p in 0..2 {
            for k in 0..NUM_CLASSES {
                out[p][k] += r[p * NUM_CLASSES + k];
            }
        }
        out
    }
}

/// Element-wise mean of equally long vectors (a single vector is returned
/// as it is, so a one-member net gives exactly its own output).
pub(super) fn mean_of(mut outs: impl Iterator<Item = Vec<f32>>) -> Vec<f32> {
    let mut sum = outs.next().expect("a leaf net has at least one member");
    let mut n = 1usize;
    for out in outs {
        for (s, v) in sum.iter_mut().zip(&out) {
            *s += v;
        }
        n += 1;
    }
    if n > 1 {
        let inv = 1.0 / n as f32;
        sum.iter_mut().for_each(|s| *s *= inv);
    }
    sum
}

impl Member {
    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &f32> {
        self.mu
            .iter()
            .chain(&self.sd)
            .chain(self.layers.iter().flat_map(|l| l.w.iter().chain(&l.b)))
    }

    #[cfg(feature = "card")]
    pub(super) fn as_ref(&self) -> MemberRef<'_> {
        MemberRef {
            mu: &self.mu,
            sd: &self.sd,
            layers: self
                .layers
                .iter()
                .map(|l| LayerRef {
                    rows: l.rows,
                    cols: l.cols,
                    w: &l.w,
                    b: &l.b,
                })
                .collect(),
        }
    }

    pub(super) fn sizes(&self) -> Vec<usize> {
        std::iter::once(self.layers[0].rows)
            .chain(self.layers.iter().map(|l| l.cols))
            .collect()
    }

    /// Take out the weight that does no work (see the module's notes).
    ///
    /// First every weight and bias below the smallest normal f32 (1.2e-38)
    /// becomes 0. Then a hidden unit goes when nothing reads it (its weights
    /// into the next layer are all 0) or when it is always 0 (no weight
    /// comes into it and its bias is not above 0), again and again until
    /// none is left, since a unit that goes can leave another without a
    /// reader. A unit with no weight coming in and a bias above 0 is a
    /// constant the next layer reads, and stays.
    ///
    /// Taking a unit out drops terms that were exactly 0 from the sums and
    /// keeps the order of the others, so the second step changes no bit of
    /// the output. The first step is also applied when exporting the
    /// shipped nets (tools/datagen/tidy_leafnet.py).
    pub(super) fn tidy(&mut self) {
        for layer in &mut self.layers {
            for v in layer.w.iter_mut().chain(&mut layer.b) {
                if v.abs() < f32::MIN_POSITIVE {
                    *v = 0.0;
                }
            }
        }
        loop {
            let mut removed = false;
            // hidden layer k: the outputs of layers[k], the inputs of layers[k + 1]
            for k in (0..self.layers.len() - 1).rev() {
                let (into, out_of) = (&self.layers[k], &self.layers[k + 1]);
                let mut keep: Vec<bool> = (0..into.cols)
                    .map(|j| {
                        let read = out_of.w[j * out_of.cols..(j + 1) * out_of.cols]
                            .iter()
                            .any(|&w| w != 0.0);
                        let fed = (0..into.rows).any(|i| into.w[i * into.cols + j] != 0.0);
                        read && (fed || into.b[j] > 0.0)
                    })
                    .collect();
                // CUDA needs a nonempty layer even in a constant net. Disconnect
                // the one unit we keep so it cannot keep its neighbours alive.
                if !keep.is_empty() && !keep.iter().any(|&k| k) {
                    keep[0] = true;
                    removed |= into.w.iter().chain(&out_of.w).any(|&w| w != 0.0);
                    self.layers[k].w.fill(0.0);
                    self.layers[k + 1].w.fill(0.0);
                }
                if keep.iter().all(|&k| k) {
                    continue;
                }
                removed = true;
                let cols = keep.iter().filter(|&&k| k).count();
                let into = &mut self.layers[k];
                into.w = into
                    .w
                    .chunks_exact(into.cols)
                    .flat_map(|row| row.iter().zip(&keep).filter(|(_, &k)| k).map(|(&w, _)| w))
                    .collect();
                into.b = (into.b.iter().zip(&keep))
                    .filter(|(_, &k)| k)
                    .map(|(&b, _)| b)
                    .collect();
                into.cols = cols;
                let out_of = &mut self.layers[k + 1];
                out_of.w = out_of
                    .w
                    .chunks_exact(out_of.cols)
                    .zip(&keep)
                    .filter(|(_, &k)| k)
                    .flat_map(|(row, _)| row.iter().cloned())
                    .collect();
                out_of.rows = cols;
            }
            if !removed {
                break;
            }
        }
    }

    /// The outputs for many inputs at once. `xs` holds `each` numbers per
    /// sample, of which the net reads the first `mu.len()`.
    pub(super) fn outputs(&self, xs: &[f32], each: usize) -> Vec<f32> {
        assert!(
            self.mu.len() <= each && xs.len().is_multiple_of(each),
            "leaf net batch length {} does not match input stride {each}",
            xs.len()
        );
        if xs.is_empty() {
            return Vec::new();
        }
        let scale = self.mu.iter().zip(&self.sd);
        let mut h: Vec<f32> = xs
            .chunks_exact(each)
            .flat_map(|x| x.iter().zip(scale.clone()).map(|(v, (m, s))| (v - m) / s))
            .collect();
        for (k, layer) in self.layers.iter().enumerate() {
            let mut out = layer.run(&h);
            if k + 1 < self.layers.len() {
                relu(&mut out);
            }
            h = out;
        }
        h
    }
}

pub(super) fn relu(v: &mut [f32]) {
    v.iter_mut().for_each(|x| *x = x.max(0.0));
}

/// Outputs of a layer worked out together: their sums fill eight registers of AVX2.
const WIDE: usize = 64;
/// Inputs taken at a time: their weights for one strip of outputs (16 KB) stay
/// in the first cache while the samples of a batch go by.
const DEEP: usize = 64;

/// One input's weights for [`WIDE`] outputs.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Strip([[f32; 8]; WIDE / 8]);

/// Running a layer on the processor.
///
/// Each output adds the products of the plain loops over inputs and outputs in
/// the same order (inputs that are 0 are left out), with no fused multiply-add:
/// the bits depend neither on the processor nor on how many samples run at
/// once. The plain loops read and write every sum again for each input. Here a
/// strip of outputs stays in registers while the inputs go by.
impl Layer {
    pub(super) fn new(rows: usize, w: Vec<f32>, b: Vec<f32>) -> Self {
        assert_eq!(w.len(), rows * b.len());
        Layer {
            rows,
            cols: b.len(),
            w,
            b,
            strips: OnceLock::new(),
        }
    }

    /// The outputs of many samples, back to back like their inputs.
    pub(super) fn run(&self, xs: &[f32]) -> Vec<f32> {
        assert!(
            xs.len().is_multiple_of(self.rows),
            "layer input length {} is not a multiple of {}",
            xs.len(),
            self.rows
        );
        if xs.is_empty() {
            return Vec::new();
        }
        let mut sums = self.b.repeat(xs.len() / self.rows);
        self.add(0, self.rows, xs, &mut sums);
        sums
    }

    /// Add what `n` of the inputs, from input `from` on, put into the outputs
    /// of many samples: `sums[s][j] += xs[s][i] * w[from + i][j]`.
    pub(super) fn add(&self, from: usize, n: usize, xs: &[f32], sums: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            unsafe { self.add_avx2(from, n, xs, sums) };
            return;
        }
        self.add_portable(from, n, xs, sums);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn add_avx2(&self, from: usize, n: usize, xs: &[f32], sums: &mut [f32]) {
        self.add_portable(from, n, xs, sums);
    }

    #[inline(always)]
    fn add_portable(&self, from: usize, n: usize, xs: &[f32], sums: &mut [f32]) {
        assert!(
            n > 0
                && from + n <= self.rows
                && xs.len().is_multiple_of(n)
                && xs.len() / n * self.cols == sums.len()
        );
        if xs.is_empty() {
            return;
        }
        let strips = self.strips.get_or_init(|| self.lay());
        for at in (0..n).step_by(DEEP) {
            // for every sample, these inputs and a bit for each that is not 0
            let mut part = vec![([0f32; DEEP], 0u64); xs.len() / n];
            for ((near, live), x) in part.iter_mut().zip(xs.chunks_exact(n)) {
                near.iter_mut().zip(&x[at..]).for_each(|(n, x)| *n = *x);
                let mut bits = 0;
                for (i, x) in near.iter().enumerate() {
                    bits |= u64::from(*x != 0.0) << i;
                }
                *live = bits;
            }
            for (k, w) in strips.chunks_exact(self.rows).enumerate() {
                let w = &w[from + at..(from + n).min(from + at + DEEP)];
                for ((x, live), sums) in part.iter().zip(sums.chunks_exact_mut(self.cols)) {
                    let sums = &mut sums[k * WIDE..];
                    if let Some(sums) = sums.first_chunk_mut::<WIDE>() {
                        sweep::<{ WIDE / 8 }>(x, *live, w, sums);
                    } else {
                        match sums.len() {
                            0..=8 => sweep::<1>(x, *live, w, sums),
                            9..=32 => sweep::<4>(x, *live, w, sums),
                            _ => sweep::<{ WIDE / 8 }>(x, *live, w, sums),
                        }
                    }
                }
            }
        }
    }

    /// The weights of all inputs for the first [`WIDE`] outputs, then those
    /// for the next, filled up with zeros.
    fn lay(&self) -> Vec<Strip> {
        let mut strips = Vec::with_capacity(self.rows * self.cols.div_ceil(WIDE));
        for at in (0..self.cols).step_by(WIDE) {
            for row in self.w.chunks_exact(self.cols) {
                let mut strip = Strip(Default::default());
                for (s, w) in strip.0.as_flattened_mut().iter_mut().zip(&row[at..]) {
                    *s = *w;
                }
                strips.push(strip);
            }
        }
        strips
    }
}

/// The inputs whose bit is set in `live`, in order, into a strip of up to
/// `8 * V` sums.
#[inline(always)]
fn sweep<const V: usize>(x: &[f32; DEEP], mut live: u64, w: &[Strip], sums: &mut [f32]) {
    let mut whole = [[0f32; 8]; V];
    whole.as_flattened_mut()[..sums.len()].copy_from_slice(sums);
    let mut sum = whole; // a copy that no slice looks into stays in registers
    while live != 0 {
        let i = live.trailing_zeros() as usize;
        live &= live - 1;
        for (sum, w) in sum.iter_mut().zip(&w[i].0) {
            for k in 0..8 {
                sum[k] += x[i] * w[k];
            }
        }
    }
    whole = sum;
    sums.copy_from_slice(&whole.as_flattened()[..sums.len()]);
}

/// A net whose output ignores its input: `bias[k]` for output k (oop 169
/// then ip 169). For tests of the solver's use of the net.
#[cfg(test)]
pub(crate) fn constant_net(bias: &[f32]) -> LeafNet {
    let inputs = INPUTS;
    assert_eq!(bias.len(), 2 * NUM_CLASSES);
    LeafNet {
        header: serde_json::json!({"sizes": [inputs, 1, 2 * NUM_CLASSES]}),
        total_rule: None,
        members: vec![Member {
            mu: vec![0.0; inputs],
            sd: vec![1.0; inputs],
            layers: vec![
                Layer::new(inputs, vec![0.0; inputs], vec![0.0]),
                Layer::new(1, vec![0.0; 2 * NUM_CLASSES], bias.to_vec()),
            ],
        }],
    }
}

/// The loops [`Layer::add`] stands for, to test against.
#[cfg(test)]
impl Layer {
    pub(super) fn add_plainly(&self, from: usize, n: usize, xs: &[f32], sums: &mut [f32]) {
        for (x, sums) in xs.chunks(n).zip(sums.chunks_mut(self.cols)) {
            for (i, x) in x.iter().enumerate().filter(|(_, x)| **x != 0.0) {
                let row = &self.w[(from + i) * self.cols..];
                sums.iter_mut().zip(row).for_each(|(s, w)| *s += x * w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_adds_what_plain_loops_add_to_the_bit() {
        let mut k = 5u32;
        let mut next = || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let mut some = |n: usize, second: f32, last: f32| -> Vec<f32> {
            let number = |i: usize| next() * [1.0, second, 1.0, 1.0, last][i % 5];
            (0..n).map(number).collect()
        };
        // outputs that fill strips, and strips with room for 8, 32 and 64 of them
        for (rows, cols) in [(9, 1), (70, 8), (131, 64), (64, 65), (200, 97), (129, 170)] {
            let w = some(rows * cols, 0.0, 1e-37);
            let layer = Layer::new(rows, w, some(cols, 1.0, 1.0));
            for (from, n) in [(0, rows), (0, 8), (8, rows - 8), (rows - 1, 1)] {
                for samples in [0, 1, 3] {
                    let xs = some(samples * n, 0.0, 1.0);
                    let mut want = layer.b.repeat(samples);
                    let mut got = [want.clone(), want.clone()];
                    layer.add_plainly(from, n, &xs, &mut want);
                    layer.add(from, n, &xs, &mut got[0]);
                    layer.add_portable(from, n, &xs, &mut got[1]);
                    for got in got {
                        let same = got
                            .iter()
                            .zip(&want)
                            .all(|(a, b)| a.to_bits() == b.to_bits());
                        assert!(same, "{rows} x {cols}, {n} from {from}, {samples} samples");
                    }
                }
            }
        }
    }

    #[test]
    fn tiny_weights_after_cancellation_signed_zero_and_empty_batches_match_plain_loops() {
        // Exact cancellation of a positive bias leaves a 2^-110 term that a second layer
        // amplifies by 2^110; every weight bit must survive packing intact.
        let tiny = 2f32.powi(-110);
        let big = 2f32.powi(110);
        let l1 = Layer::new(2, vec![-1.0, tiny], vec![1.0]);
        let l2 = Layer::new(1, vec![big], vec![1.0]);
        // Empty batches return immediately without initializing packed strips.
        assert!(l1.run(&[]).is_empty());
        assert!(l1.strips.get().is_none());
        let mut h = l1.run(&[1.0, 1.0]);
        relu(&mut h);
        let out = l2.run(&h);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].to_bits(), 2.0f32.to_bits());
        let mut plain_h = l1.b.clone();
        l1.add_plainly(0, 2, &[1.0, 1.0], &mut plain_h);
        relu(&mut plain_h);
        let mut plain_out = l2.b.clone();
        l2.add_plainly(0, 1, &plain_h, &mut plain_out);
        assert_eq!(out[0].to_bits(), plain_out[0].to_bits());

        // Zero bias with tiny weight and signed-zero preservation in Layer::run.
        let zero_bias = Layer::new(1, vec![tiny], vec![0.0]);
        let got = zero_bias.run(&[1.0]);
        assert_eq!(got[0].to_bits(), tiny.to_bits());
        let neg_zero = Layer::new(1, vec![1.0], vec![-0.0]);
        let mut neg_plain = neg_zero.b.clone();
        neg_zero.add_plainly(0, 1, &[0.0], &mut neg_plain);
        assert_eq!(neg_zero.run(&[0.0])[0].to_bits(), neg_plain[0].to_bits());
        assert_eq!(neg_zero.run(&[0.0])[0].to_bits(), (-0.0f32).to_bits());
    }

    fn tiny_net(seed: u32) -> Vec<u8> {
        tiny_net_of(seed, INPUTS)
    }

    fn tiny_net_of(seed: u32, inputs: usize) -> Vec<u8> {
        // inputs -> 3 -> 338 with deterministic weights
        let sizes = [inputs, 3, 2 * NUM_CLASSES];
        let header = serde_json::json!({"format": "gtopen-leaf-net", "version": 1, "sizes": sizes});
        let blob = serde_json::to_vec(&header).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend((blob.len() as u32).to_le_bytes());
        bytes.extend(&blob);
        let mut k = seed;
        let mut next = || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            ((k >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.2
        };
        let mut vals: Vec<f32> = Vec::new();
        vals.extend((0..sizes[0]).map(|_| 0.1));
        vals.extend((0..sizes[0]).map(|_| 2.0));
        for w in sizes.windows(2) {
            vals.extend((0..w[0] * w[1]).map(|_| next()));
            vals.extend((0..w[1]).map(|_| next()));
        }
        for v in vals {
            bytes.extend(v.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn loads_and_runs_a_net() {
        let net = LeafNet::from_bytes(&tiny_net(7)).unwrap();
        let r = vec![0.5f32; NUM_CLASSES];
        let b = vec![0.4f32; NUM_CLASSES];
        let spot = LeafSpot {
            range: [&r, &r],
            balanced: [&b, &b],
            pot_bb: 6.0,
            stack_bb: 97.0,
            rake_frac: 0.05,
            rake_cap_bb: 3.0,
            pot_type: 1,
        };
        let x = LeafNet::features(&spot);
        assert_eq!(x.len(), INPUTS);
        assert_eq!(x[0], 1.0, "ranges are scaled so the largest weight is 1");
        assert_eq!(&x[x.len() - 4..], &[0.0, 1.0, 0.0, 0.0]);
        let v = net.values(&spot);
        assert!(v.iter().flatten().all(|x| x.is_finite()));
        // residual is the difference from balanced
        let res = net.residual(&x);
        assert!((v[1][5] - (0.4 + res[NUM_CLASSES + 5])).abs() < 1e-6);
        // a batch gives exactly the per-input numbers
        let b2 = vec![0.1f32; NUM_CLASSES];
        let other = LeafSpot {
            balanced: [&b2, &b],
            pot_bb: 20.0,
            pot_type: 2,
            ..spot
        };
        let mut xs = x.clone();
        xs.extend(LeafNet::features(&other));
        let batch = net.residual_batch(&xs);
        assert_eq!(&batch[..2 * NUM_CLASSES], &res[..]);
        assert_eq!(
            &batch[2 * NUM_CLASSES..],
            &net.residual(&LeafNet::features(&other))[..]
        );
    }

    #[test]
    fn an_ensemble_is_the_mean_of_its_members() {
        let (a, b, c) = (tiny_net(3), tiny_net(11), tiny_net(29));
        let nets = || [&a, &b, &c].map(|bytes| LeafNet::from_bytes(bytes).unwrap());
        let ens = LeafNet::ensemble(nets().into());
        assert_eq!(ens.members(), 3);
        // the file round trip keeps every member
        let ens = LeafNet::from_bytes(&ens.to_bytes()).unwrap();
        assert_eq!(ens.members(), 3);
        let r = vec![0.5f32; NUM_CLASSES];
        let bal = vec![0.4f32; NUM_CLASSES];
        let spot = LeafSpot {
            range: [&r, &r],
            balanced: [&bal, &bal],
            pot_bb: 6.0,
            stack_bb: 97.0,
            rake_frac: 0.05,
            rake_cap_bb: 3.0,
            pot_type: 1,
        };
        let x = LeafNet::features(&spot);
        let singles: Vec<Vec<f32>> = nets().iter().map(|n| n.residual(&x)).collect();
        assert!(singles[0] != singles[1], "the members differ");
        let got = ens.residual(&x);
        for k in 0..2 * NUM_CLASSES {
            let want = (singles[0][k] + singles[1][k] + singles[2][k]) / 3.0;
            assert!(
                (got[k] - want).abs() < 1e-6,
                "output {k}: {} vs {want}",
                got[k]
            );
        }
        let mut xs = x.clone();
        xs.extend(x.iter().map(|v| v * 0.5));
        let batch = ens.residual_batch(&xs);
        assert_eq!(&batch[..2 * NUM_CLASSES], &got[..]);
        // a member list that does not match the data is refused
        let mut bytes = LeafNet::ensemble(nets().into()).to_bytes();
        bytes.truncate(bytes.len() - 4);
        assert!(LeafNet::from_bytes(&bytes).is_err());
        // one net read as an ensemble of two (trailing data missing) is refused too
        let single = LeafNet::from_bytes(&a).unwrap();
        let sizes = single.header["sizes"].clone();
        let two = LeafNet {
            header: serde_json::json!({"sizes": sizes, "ensemble": [sizes, sizes]}),
            total_rule: None,
            members: single.members,
        };
        assert!(LeafNet::from_bytes(&two.to_bytes()).is_err());
    }

    #[test]
    fn a_total_rule_in_the_header_is_read_with_the_net() {
        let mut net = LeafNet::from_bytes(&tiny_net(7)).unwrap();
        assert!(net.total_rule.is_none());
        net.header["total_rule"] = serde_json::json!({"form": "share",
            "coef": {"limped": [0.4, 0, 0, 0], "srp": [0.5, 0, 0, 0], "3bet": [0.8, 0, 0, 0], "4bet": [0.3, 0, 0, 0]},
            "valid": {"rake_frac": [0.05, 0.05], "cap_over_pot": [0.05, 2.0], "pot_bb": [2, 100], "stack_over_pot": [0.3, 60]}});
        let read = LeafNet::from_bytes(&net.to_bytes()).unwrap();
        assert!(read.total_rule.is_some());
        // a rule that cannot be read refuses the file instead of being dropped
        net.header["total_rule"]["form"] = serde_json::json!("cubic");
        let err = LeafNet::from_bytes(&net.to_bytes()).err().unwrap();
        assert!(err.contains("total_rule"), "{err}");
    }

    #[test]
    fn a_near_zero_net_builds_its_extra_inputs_itself() {
        // output k of this net is the "near zero" input of class k, and nothing else
        let mut first = vec![0f32; INPUTS_NEAR_ZERO * 2 * NUM_CLASSES];
        for k in 0..2 * NUM_CLASSES {
            first[(INPUTS + k) * 2 * NUM_CLASSES + k] = 1.0;
        }
        let net = LeafNet {
            header: serde_json::json!({"sizes": [INPUTS_NEAR_ZERO, 2 * NUM_CLASSES]}),
            total_rule: None,
            members: vec![Member {
                mu: vec![0.0; INPUTS_NEAR_ZERO],
                sd: vec![1.0; INPUTS_NEAR_ZERO],
                layers: vec![Layer::new(
                    INPUTS_NEAR_ZERO,
                    first,
                    vec![0.0; 2 * NUM_CLASSES],
                )],
            }],
        };
        let net = LeafNet::from_bytes(&net.to_bytes()).unwrap();
        // out of position: class 0 not held, class 1 at a thousandth, class 2 at a fiftieth, class 3 the most played
        let mut oop = vec![0.5f32; NUM_CLASSES];
        (oop[0], oop[1], oop[2], oop[3]) = (0.0, 0.002, 0.04, 2.0);
        let ip = vec![1.0f32; NUM_CLASSES];
        let bal = vec![0.4f32; NUM_CLASSES];
        let spot = LeafSpot {
            range: [&oop, &ip],
            balanced: [&bal, &bal],
            pot_bb: 6.0,
            stack_bb: 97.0,
            rake_frac: 0.05,
            rake_cap_bb: 3.0,
            pot_type: 1,
        };
        let x = LeafNet::features(&spot);
        assert_eq!(
            x.len(),
            INPUTS,
            "callers hand over the first layout whatever the net"
        );
        let r = net.residual(&x);
        let want = |w: f32| (-w / NEAR_ZERO_TAU).exp();
        assert_eq!(r[0], 1.0, "a hand the range does not hold");
        assert!((r[1] - want(0.001)).abs() < 1e-6 && r[1] > 0.95, "{}", r[1]);
        assert!((r[2] - want(0.02)).abs() < 1e-6, "{}", r[2]);
        assert!(r[3] < 1e-20, "the most played hand: {}", r[3]);
        assert!((r[4] - want(0.25)).abs() < 1e-9);
        assert!(
            r[NUM_CLASSES..].iter().all(|&v| v < 1e-20),
            "in position every hand is at full weight"
        );
        // a batch gives exactly the per-input numbers
        let other = LeafSpot {
            range: [&ip, &oop],
            ..spot
        };
        let mut xs = x.clone();
        xs.extend(LeafNet::features(&other));
        let batch = net.residual_batch(&xs);
        assert_eq!(&batch[..2 * NUM_CLASSES], &r[..]);
        assert_eq!(
            &batch[2 * NUM_CLASSES..],
            &net.residual(&LeafNet::features(&other))[..]
        );
        // both layouts in one ensemble: each member builds what it was trained with
        let plain = LeafNet::from_bytes(&tiny_net(7)).unwrap();
        let wide = LeafNet::from_bytes(&tiny_net_of(7, INPUTS_NEAR_ZERO)).unwrap();
        let (a, b) = (plain.residual(&x), wide.residual(&x));
        let both = LeafNet::from_bytes(&LeafNet::ensemble(vec![plain, wide]).to_bytes()).unwrap();
        let got = both.residual(&x);
        for k in 0..2 * NUM_CLASSES {
            assert!((got[k] - (a[k] + b[k]) / 2.0).abs() < 1e-6);
        }
        // any other first layer is refused
        assert!(LeafNet::from_bytes(&tiny_net_of(7, INPUTS + 1)).is_err());
    }

    /// A net file from its layer sizes and numbers (mean 0, scale 1).
    fn net_file(sizes: &[usize], layers: &[(Vec<f32>, Vec<f32>)]) -> Vec<u8> {
        let header = serde_json::json!({"format": "gtopen-leaf-net", "version": 1, "sizes": sizes});
        let blob = serde_json::to_vec(&header).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend((blob.len() as u32).to_le_bytes());
        bytes.extend(&blob);
        let mut vals = vec![0f32; sizes[0]];
        vals.extend(vec![1f32; sizes[0]]);
        for (w, b) in layers {
            vals.extend(w);
            vals.extend(b);
        }
        for v in vals {
            bytes.extend(v.to_le_bytes());
        }
        bytes
    }

    /// Deterministic inputs that look like a solve's: ranges with hands left
    /// out and hands played a little, values as shares of the pot.
    fn test_inputs(count: u32) -> Vec<Vec<f32>> {
        let mut k = 12345u32;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        (0..count)
            .map(|n| {
                let hole = 0.2 * (n % 5) as f32; // the share of hands a range leaves out
                let range = |next: &mut dyn FnMut() -> f32| -> Vec<f32> {
                    (0..NUM_CLASSES)
                        .map(|_| match next() {
                            u if u < hole => 0.0,
                            u if u < hole + 0.1 => 0.01 * next(),
                            _ => next(),
                        })
                        .collect()
                };
                let (oop, ip) = (range(&mut next), range(&mut next));
                let b0: Vec<f32> = (0..NUM_CLASSES).map(|_| next()).collect();
                let b1: Vec<f32> = b0.iter().map(|v| 0.95 - v).collect();
                LeafNet::features(&LeafSpot {
                    range: [&oop, &ip],
                    balanced: [&b0, &b1],
                    pot_bb: 2.0 + 60.0 * next() as f64,
                    stack_bb: 5.0 + 190.0 * next() as f64,
                    rake_frac: if n % 3 == 0 { 0.0 } else { 0.05 },
                    rake_cap_bb: 3.0,
                    pot_type: n as usize % POT_TYPES.len(),
                })
            })
            .collect()
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    #[test]
    fn dead_weight_goes_and_the_output_stays() {
        // Unit 0 works. Unit 1 is read by nothing.
        // Unit 2 has no weight coming in and a bias below 0: always 0. Unit 3 has no weight
        // coming in and a bias above 0: a constant the outputs read. The rest are subnormal.
        let (h, out) = (12usize, 2 * NUM_CLASSES);
        let tiny = f32::MIN_POSITIVE / 4.0; // subnormal
        let mut w0 = vec![tiny; INPUTS * h];
        for i in 0..INPUTS {
            w0[i * h] = 0.001 * (i % 7) as f32 - 0.002;
            w0[i * h + 1] = 0.003;
            w0[i * h + 2] = if i % 2 == 0 { tiny } else { -tiny };
            w0[i * h + 3] = tiny;
        }
        w0[0] = f32::MIN_POSITIVE; // the smallest normal weight stays
        let mut b0 = vec![tiny; h];
        b0[..4].copy_from_slice(&[0.3, 0.1, -0.5, 0.25]);
        let mut w1 = vec![-tiny; h * out];
        for j in 0..out {
            w1[j] = 0.01 * (j % 11) as f32 - 0.04;
            w1[out + j] = -tiny;
            w1[2 * out + j] = 0.7;
            w1[3 * out + j] = 0.02 * (j % 3) as f32;
        }
        let b1: Vec<f32> = (0..out).map(|j| 0.001 * j as f32 - 0.1).collect();
        let bytes = net_file(&[INPUTS, h, out], &[(w0, b0), (w1, b1)]);
        let (raw, net) = (
            LeafNet::parse(&bytes).unwrap(),
            LeafNet::from_bytes(&bytes).unwrap(),
        );
        assert_eq!(
            raw.working_sizes(),
            [[INPUTS, h, out]],
            "parse leaves the file as it is"
        );
        assert_eq!(
            net.working_sizes(),
            [[INPUTS, 2, out]],
            "units 0 and 3 stay"
        );
        let work = |net: &LeafNet| {
            net.members[0]
                .layers
                .iter()
                .map(|l| l.w.len())
                .sum::<usize>()
        };
        assert!(4 * work(&net) < work(&raw));
        assert_eq!(net.members[0].layers[0].w[0], f32::MIN_POSITIVE);
        assert!(net.members[0].values().all(|v| !v.is_subnormal()));
        let xs = test_inputs(6);
        for x in &xs {
            let (a, b) = (raw.residual(x), net.residual(x));
            assert!(a.iter().any(|v| v.abs() > 0.01), "the net says something");
            assert_eq!(bits(&a), bits(&b));
        }
        let flat: Vec<f32> = xs.iter().flatten().cloned().collect();
        let singles: Vec<f32> = xs.iter().flat_map(|x| raw.residual(x)).collect();
        assert_eq!(bits(&net.residual_batch(&flat)), bits(&singles));
    }

    #[test]
    fn a_unit_left_without_a_reader_goes_too() {
        // 686 -> 2 -> 2 -> 338. The second layer's unit 1 is read by nothing; once it is out,
        // the first layer's unit 1, which only it read, has no reader either.
        let out = 2 * NUM_CLASSES;
        let w0: Vec<f32> = (0..INPUTS * 2).map(|i| 0.001 * (i % 5) as f32).collect();
        let w1 = vec![0.5, 0.0, 0.0, 0.4]; // unit 0 -> unit 0, unit 1 -> unit 1
        let mut w2 = vec![0f32; 2 * out];
        w2[..out]
            .iter_mut()
            .enumerate()
            .for_each(|(j, w)| *w = 0.01 * (j % 4) as f32);
        let layers = [
            (w0, vec![0.1, 0.2]),
            (w1, vec![0.05, 0.3]),
            (w2, vec![0.01; out]),
        ];
        let bytes = net_file(&[INPUTS, 2, 2, out], &layers);
        let net = LeafNet::from_bytes(&bytes).unwrap();
        assert_eq!(net.working_sizes(), [[INPUTS, 1, 1, out]]);
        let x = &test_inputs(1)[0];
        assert_eq!(net.residual(x), LeafNet::parse(&bytes).unwrap().residual(x));
    }

    #[test]
    fn the_shipped_nets_are_already_tidy() {
        use crate::preflop::leafnet_catalog::SHIPPED_NETS;
        let xs = test_inputs(8);
        let flat: Vec<_> = xs.iter().flatten().copied().collect();
        for shipped in SHIPPED_NETS {
            let path = format!("cache/{}", shipped.file);
            let bytes = std::fs::read(crate::files::shipped(&path)).unwrap();
            assert!(bytes.len() < 6_000_000, "{path}");
            let raw = LeafNet::parse(&bytes).unwrap();
            let net = LeafNet::from_bytes(&bytes).unwrap();
            assert!(
                raw.members
                    .iter()
                    .flat_map(Member::values)
                    .all(|x| !x.is_subnormal()),
                "{path}"
            );
            assert_eq!(raw.working_sizes(), net.working_sizes(), "{path}");
            let want = raw.residual_batch(&flat);
            assert!(want.iter().all(|v| v.is_finite()), "{path}");
            assert!(want.iter().any(|v| v.abs() > 0.01), "{path}");
            assert_eq!(bits(&want), bits(&net.residual_batch(&flat)), "{path}");
            assert_eq!(
                bits(&want[..2 * NUM_CLASSES]),
                bits(&net.residual(&xs[0])),
                "{path}"
            );
        }
    }

    #[test]
    fn rejects_bad_files() {
        assert!(LeafNet::from_bytes(b"nope").is_err());
        let mut bytes = tiny_net(1);
        bytes.truncate(bytes.len() - 4);
        assert!(LeafNet::from_bytes(&bytes).is_err());
    }
}
