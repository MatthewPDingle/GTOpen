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
//!
//! Running it on the processor. The nets here, the three-player net and the
//! payout net all run on [`Strips`]: the weights once more, in the order they
//! are read. Each output adds the same products in the same order as the plain
//! double loop over inputs and outputs, with no fused multiply-add, so the
//! numbers do not depend on the processor (as in pairwise.rs), nor on how many
//! inputs run at once. Weights too small to be heard ([`SILENT`]) are left out;
//! the payout net has none.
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

#[derive(Clone)]
pub(super) struct Layer {
    pub(super) rows: usize,
    pub(super) cols: usize,
    /// Row-major, input-major: `w[i * cols + j]` links input i to output j.
    pub(super) w: Vec<f32>,
    pub(super) b: Vec<f32>,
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
    /// The layers as the processor runs them, made when they are first
    /// needed: a solve on the card does without.
    pub(super) strips: OnceLock<Vec<Strips>>,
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
                layers.push(Layer {
                    rows,
                    cols,
                    w: take(rows * cols)?,
                    b: take(cols)?,
                });
            }
            if sd
                .iter()
                .any(|&s| s.partial_cmp(&0.0) != Some(Ordering::Greater))
            {
                return Err("leaf net has invalid numbers".into());
            }
            members.push(Member {
                mu,
                sd,
                layers,
                strips: OnceLock::new(),
            });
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
    /// The weights are read once for up to 32 inputs instead of once per
    /// input, which takes half the time for the thousands of leaves of a big
    /// preflop tree. Same numbers as calling `residual` on each input.
    pub fn residual_batch(&self, xs: &[f32]) -> Vec<f32> {
        let xs = xs.as_chunks::<INPUTS>().0;
        // the same for every member that takes them, and an exp for every hand held
        let extra: Vec<f32> = if self.members.iter().any(Member::takes_near_zero) {
            xs.iter().flat_map(near_zero).collect()
        } else {
            Vec::new()
        };
        mean_of(self.members.iter().map(|m| {
            let extra = if m.takes_near_zero() { &extra[..] } else { &[] };
            m.outputs(xs.len(), xs.as_flattened(), extra)
        }))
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

/// The inputs the "near zero" layout adds: one per class and player.
fn near_zero(x: &[f32; INPUTS]) -> impl Iterator<Item = f32> + '_ {
    x[..INPUTS_NEAR_ZERO - INPUTS].iter().map(|w| {
        let w = w.clamp(0.0, 1.0);
        if w == 0.0 {
            1.0 // a hand the range does not hold, as most: what exp gives for 0
        } else {
            (-w / NEAR_ZERO_TAU).exp()
        }
    })
}

/// Element-wise mean of equally long vectors (a single vector is returned
/// as it is, so a one-member net gives exactly its own output).
fn mean_of(mut outs: impl Iterator<Item = Vec<f32>>) -> Vec<f32> {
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
        Self::take_out_below(&mut self.layers, f32::MIN_POSITIVE);
        self.strips.take();
    }

    /// `tidy` for these layers, with every weight and bias below `least` as 0.
    fn take_out_below(layers: &mut [Layer], least: f32) {
        for layer in layers.iter_mut() {
            for v in layer.w.iter_mut().chain(&mut layer.b) {
                *v = if v.abs() < least { 0.0 } else { *v };
            }
        }
        loop {
            let mut removed = false;
            // hidden layer k: the outputs of layers[k], the inputs of layers[k + 1]
            for k in (0..layers.len() - 1).rev() {
                let (into, out_of) = (&layers[k], &layers[k + 1]);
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
                    layers[k].w.fill(0.0);
                    layers[k + 1].w.fill(0.0);
                }
                if keep.iter().all(|&k| k) {
                    continue;
                }
                removed = true;
                let cols = keep.iter().filter(|&&k| k).count();
                let into = &mut layers[k];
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
                let out_of = &mut layers[k + 1];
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

    /// Whether it was trained with the "near zero" inputs.
    fn takes_near_zero(&self) -> bool {
        self.mu.len() == INPUTS_NEAR_ZERO
    }

    /// The layers as the processor runs them.
    fn strips(&self) -> &[Strips] {
        self.strips.get_or_init(|| {
            let mut layers = self.layers.clone();
            Self::take_out_below(&mut layers, SILENT);
            layers
                .iter()
                .map(|l| Strips::new(l.cols, &l.w, &l.b))
                .collect()
        })
    }

    /// The output for one input vector that holds all the net takes.
    pub(super) fn residual(&self, x: &[f32]) -> Vec<f32> {
        self.outputs(1, x, &[])
    }

    /// The outputs for `n` input vectors, back to back like the inputs. A
    /// sample's inputs are its part of `xs`, then its part of `extra`.
    fn outputs(&self, n: usize, xs: &[f32], extra: &[f32]) -> Vec<f32> {
        let strips = self.strips();
        let inputs = self.mu.len();
        assert_eq!(xs.len() + extra.len(), n * inputs);
        let mut h = vec![Eight::default(); n * inputs.div_ceil(8)];
        for (s, row) in h.chunks_exact_mut(inputs.div_ceil(8)).enumerate() {
            let row = &mut flat_mut(row)[..inputs];
            let (x, more) = row.split_at_mut(xs.len() / n);
            x.copy_from_slice(&xs[s * x.len()..][..x.len()]);
            more.copy_from_slice(&extra[s * more.len()..][..more.len()]);
            for ((x, mu), sd) in row.iter_mut().zip(&self.mu).zip(&self.sd) {
                *x = (*x - mu) / sd;
            }
        }
        let mut next = Vec::new();
        for (k, layer) in strips.iter().enumerate() {
            layer.run(&h, k + 1 < strips.len(), &mut next);
            std::mem::swap(&mut h, &mut next);
        }
        let last = &self.layers[self.layers.len() - 1];
        let mut out = Vec::with_capacity(n * last.cols);
        for row in h.chunks_exact(last.cols.div_ceil(8)) {
            out.extend_from_slice(&flat(row)[..last.cols]);
        }
        out
    }

    /// How many weights the processor reads for an input with no zeros.
    #[cfg(test)]
    pub(super) fn weights_used(&self) -> usize {
        self.strips().iter().map(|l| 8 * l.w.len()).sum()
    }

    /// What [`Self::residual`] gives, by the plain loops over every weight.
    #[cfg(test)]
    pub(super) fn residual_plain(&self, x: &[f32]) -> Vec<f32> {
        let mut x = x.to_vec();
        if self.takes_near_zero() {
            let extra: Vec<f32> = x[..2 * NUM_CLASSES]
                .iter()
                .map(|w| (-w.clamp(0.0, 1.0) / NEAR_ZERO_TAU).exp())
                .collect();
            x.extend(extra);
        }
        let mut h: Vec<f32> = (x.iter().zip(&self.mu).zip(&self.sd))
            .map(|((v, m), s)| (v - m) / s)
            .collect();
        for (k, layer) in self.layers.iter().enumerate() {
            let mut out = layer.b.clone();
            for (&x, row) in h.iter().zip(layer.w.chunks_exact(layer.cols)) {
                if x != 0.0 {
                    out.iter_mut().zip(row).for_each(|(o, w)| *o += x * w);
                }
            }
            if k + 1 < self.layers.len() {
                out.iter_mut().for_each(|o| *o = o.max(0.0));
            }
            h = out;
        }
        h
    }
}

/// A weight or bias below this cannot be heard, and [`Member::strips`] leaves
/// it out.
///
/// Weight decay leaves weights far smaller than the smallest a net uses: the
/// shipped three-player net holds over 125,000 between 1e-38 and 1e-33. They
/// are ordinary numbers, but their products with an input often are not: below
/// 1.2e-38 a processor works on a slow path, and that took most of the net's
/// time. Leaving out weights below 1e-32 removes those subnormal-producing
/// units while staying well below any f32 output ULP on the shipped nets.
const SILENT: f32 = 1e-32;

/// Eight numbers side by side, what an AVX2 register holds. The nets run on
/// rows of whole eights, filled up with zeros.
#[derive(Clone, Copy, Default)]
#[repr(C, align(32))]
pub(super) struct Eight(pub(super) [f32; 8]);

/// `v` in whole eights.
pub(super) fn eights(v: &[f32]) -> impl Iterator<Item = Eight> + '_ {
    let (whole, rest) = v.as_chunks::<8>();
    let last = (!rest.is_empty()).then(|| {
        let mut e = Eight::default();
        e.0[..rest.len()].copy_from_slice(rest);
        e
    });
    whole.iter().map(|e| Eight(*e)).chain(last)
}

/// The numbers in whole eights, one after another.
pub(super) fn flat(v: &[Eight]) -> &[f32] {
    // SAFETY: an Eight is eight f32 and no padding, since its size is its alignment
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), 8 * v.len()) }
}

fn flat_mut(v: &mut [Eight]) -> &mut [f32] {
    // SAFETY: as in `flat`
    unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr().cast(), 8 * v.len()) }
}

/// Eights in a full strip. Eight sums, an input and a product fit in the
/// sixteen registers of AVX2.
const WIDE: usize = 8;
/// Inputs taken at a time, a bit each in the mask of those that are not zero.
const DEEP: usize = 64;
/// Samples taken at a time.
const MANY: usize = 32;

/// One layer as the processor runs it: its outputs in strips of up to 64.
///
/// A strip's sums stay in registers while the inputs go by; the plain loops
/// read and write every sum again for each input. The weights lie in the
/// order they are read, strip by strip and in a strip input by input, and
/// those of [`DEEP`] inputs (16 KB a strip) stay in the first cache while the
/// samples of a batch go by.
pub(super) struct Strips {
    rows: usize,
    w: Vec<Eight>,
    b: Vec<Eight>,
}

impl Strips {
    /// From weights as [`Layer`] holds them.
    pub(super) fn new(cols: usize, w: &[f32], b: &[f32]) -> Self {
        assert!(!w.is_empty() && w.len().is_multiple_of(cols) && b.len() == cols);
        let mut laid = Vec::with_capacity(w.len() / cols * cols.div_ceil(8));
        for from in (0..cols).step_by(8 * WIDE) {
            let to = cols.min(from + 8 * WIDE);
            for row in w.chunks_exact(cols) {
                laid.extend(eights(&row[from..to]));
            }
        }
        Strips {
            rows: w.len() / cols,
            w: laid,
            b: eights(b).collect(),
        }
    }

    /// Eights of a sample's outputs.
    pub(super) fn width(&self) -> usize {
        self.b.len()
    }

    /// The layer's outputs for every sample in `xs`, into `out`.
    pub(super) fn run(&self, xs: &[Eight], relu: bool, out: &mut Vec<Eight>) {
        out.clear();
        for _ in 0..xs.len() / self.rows.div_ceil(8) {
            out.extend_from_slice(&self.b);
        }
        self.add(xs, relu, out);
    }

    /// Add every sample's products to its sums, `out[j] += x[i] * w[i][j]`
    /// for i = 0, 1, 2, ..., less those of inputs that are zero. With `relu`
    /// a sum that ends below zero becomes zero.
    pub(super) fn add(&self, xs: &[Eight], relu: bool, out: &mut [Eight]) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            unsafe { self.add_avx2(xs, relu, out) };
            return;
        }
        self.add_portable(xs, relu, out);
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[target_feature(enable = "avx2")]
    unsafe fn add_avx2(&self, xs: &[Eight], relu: bool, out: &mut [Eight]) {
        self.add_portable(xs, relu, out);
    }

    #[inline(always)]
    fn add_portable(&self, xs: &[Eight], relu: bool, out: &mut [Eight]) {
        let (deep, width) = (self.rows.div_ceil(8), self.width());
        assert!(xs.len().is_multiple_of(deep));
        assert_eq!(xs.len() / deep * width, out.len());
        for (xs, out) in xs.chunks(MANY * deep).zip(out.chunks_mut(MANY * width)) {
            for from in (0..deep).step_by(DEEP / 8) {
                let part = from..deep.min(from + DEEP / 8);
                let mut busy = [0u64; MANY];
                for (busy, x) in busy.iter_mut().zip(xs.chunks_exact(deep)) {
                    *busy = not_zero(&x[part.clone()]);
                }
                for at in (0..width).step_by(WIDE) {
                    let wide = WIDE.min(width - at);
                    let w = &self.w[at * self.rows..][8 * from * wide..];
                    let samples = xs.chunks_exact(deep).zip(out.chunks_exact_mut(width));
                    for (&busy, (x, out)) in busy.iter().zip(samples) {
                        let (x, out) = (flat(&x[part.clone()]), &mut out[at..at + wide]);
                        match wide {
                            1 => strip::<1>(busy, x, w, out),
                            2 => strip::<2>(busy, x, w, out),
                            3 => strip::<3>(busy, x, w, out),
                            4 => strip::<4>(busy, x, w, out),
                            5 => strip::<5>(busy, x, w, out),
                            6 => strip::<6>(busy, x, w, out),
                            7 => strip::<7>(busy, x, w, out),
                            _ => strip::<WIDE>(busy, x, w, out),
                        }
                    }
                }
            }
        }
        if relu {
            for v in flat_mut(out) {
                *v = v.max(0.0);
            }
        }
    }
}

/// A bit for each input that is not zero, of up to [`DEEP`].
#[inline(always)]
fn not_zero(x: &[Eight]) -> u64 {
    let mut busy = 0u64;
    for (k, x) in x.iter().enumerate() {
        let mut eight = 0u8;
        for (bit, &v) in x.0.iter().enumerate() {
            eight |= ((v != 0.0) as u8) << bit;
        }
        busy |= (eight as u64) << (8 * k);
    }
    busy
}

/// One strip of one sample, over the inputs whose bit is set in `busy`.
#[inline(always)]
fn strip<const V: usize>(mut busy: u64, x: &[f32], w: &[Eight], out: &mut [Eight]) {
    let out: &mut [Eight; V] = out.try_into().expect("a strip's sums");
    let (w, mut sums) = (w.as_chunks::<V>().0, *out);
    while busy != 0 {
        let i = busy.trailing_zeros() as usize;
        busy &= busy - 1;
        let v = x[i];
        for (sum, w) in sums.iter_mut().zip(&w[i]) {
            for k in 0..8 {
                sum.0[k] += v * w.0[k];
            }
        }
    }
    *out = sums;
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
                Layer {
                    rows: inputs,
                    cols: 1,
                    w: vec![0.0; inputs],
                    b: vec![0.0],
                },
                Layer {
                    rows: 1,
                    cols: 2 * NUM_CLASSES,
                    w: vec![0.0; 2 * NUM_CLASSES],
                    b: bias.to_vec(),
                },
            ],
            strips: OnceLock::new(),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                layers: vec![Layer {
                    rows: INPUTS_NEAR_ZERO,
                    cols: 2 * NUM_CLASSES,
                    w: first,
                    b: vec![0.0; 2 * NUM_CLASSES],
                }],
                strips: OnceLock::new(),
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

    /// Layers of many shapes, with inputs, weights and sums a solve may never
    /// show: zeros of both signs, subnormal numbers, infinities.
    #[test]
    fn strips_add_what_the_plain_loops_add() {
        let mut k = 99u32;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        for (rows, cols) in [
            (1, 1),
            (7, 9),
            (8, 64),
            (63, 65),
            (64, 24),
            (65, 130),
            (129, 8),
            (200, 338),
        ] {
            let mut odd = |share: f32| match next() {
                u if u < share => [0.0, -0.0][(next() * 2.0) as usize],
                u if u < share + 0.01 => 1e-39,
                u if u < share + 0.02 => -3e-20,
                _ => next() - 0.5,
            };
            let w: Vec<f32> = (0..rows * cols).map(|_| odd(0.1)).collect();
            let b: Vec<f32> = (0..cols).map(|_| odd(0.1)).collect();
            let strips = Strips::new(cols, &w, &b);
            for samples in [1usize, 2, MANY, MANY + 1, 2 * MANY + 5] {
                let mut xs: Vec<f32> = (0..samples * rows).map(|_| odd(0.6)).collect();
                if rows > 60 {
                    xs[5] = f32::INFINITY;
                    xs[(samples - 1) * rows + 60] = f32::NAN;
                }
                let laid: Vec<Eight> = xs.chunks(rows).flat_map(eights).collect();
                for relu in [false, true] {
                    let mut want = b.repeat(samples);
                    for (x, out) in xs.chunks(rows).zip(want.chunks_mut(cols)) {
                        for (&x, w) in x.iter().zip(w.chunks(cols)).filter(|(x, _)| **x != 0.0) {
                            out.iter_mut().zip(w).for_each(|(o, w)| *o += x * w);
                        }
                        if relu {
                            out.iter_mut().for_each(|o| *o = o.max(0.0));
                        }
                    }
                    let start: Vec<Eight> = (0..samples).flat_map(|_| eights(&b)).collect();
                    let (mut a, mut p) = (start.clone(), start);
                    strips.add(&laid, relu, &mut a); // as this processor runs it
                    strips.add_portable(&laid, relu, &mut p); // as any other does
                    for got in [a, p] {
                        for (got, want) in got.chunks(strips.width()).zip(want.chunks(cols)) {
                            let same = |(a, b): (&f32, &f32)| {
                                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
                            };
                            assert!(
                                flat(got).iter().zip(want).all(same),
                                "{rows} x {cols}, {samples} samples, relu {relu}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// What runs leaves out the weights below SILENT, and says the same to
    /// the bit as every weight in the file does.
    #[test]
    fn the_shipped_nets_run_as_the_plain_loops_over_every_weight() {
        use crate::preflop::leafnet_catalog::SHIPPED_NETS;
        let xs = test_inputs(37);
        for shipped in SHIPPED_NETS {
            let path = format!("cache/{}", shipped.file);
            let bytes = std::fs::read(crate::files::shipped(&path)).unwrap();
            let raw = LeafNet::parse(&bytes).unwrap();
            let net = LeafNet::from_bytes(&bytes).unwrap();
            let want: Vec<Vec<f32>> = (xs.iter())
                .map(|x| mean_of(raw.members.iter().map(|m| m.residual_plain(x))))
                .collect();
            for n in [1, 5, 32, 37] {
                let got = net.residual_batch(&xs[..n].concat());
                assert_eq!(bits(&got), bits(&want[..n].concat()), "{path}, {n} at once");
            }
        }
    }

    #[test]
    fn rejects_bad_files() {
        assert!(LeafNet::from_bytes(b"nope").is_err());
        let mut bytes = tiny_net(1);
        bytes.truncate(bytes.len() - 4);
        assert!(LeafNet::from_bytes(&bytes).is_err());
        // a layer without units
        let out = 2 * NUM_CLASSES;
        let empty = net_file(
            &[INPUTS, 0, out],
            &[(vec![], vec![]), (vec![], vec![0.1; out])],
        );
        assert!(LeafNet::from_bytes(&empty).is_err());
    }
}
