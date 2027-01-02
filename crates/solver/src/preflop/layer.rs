//! A layer of a net on the processor, for many inputs at once.
//!
//! An output is its bias plus every input times its weight. The plain way takes
//! input after input and adds its weights to all outputs, so every output is
//! read and written again for every input. Here the weights of four inputs are
//! added in one pass over the outputs, inputs of 0 are left out (most units of a
//! hidden layer are), and a block of weights is used for all input vectors while
//! it is at hand. Each output still takes its terms in the same order, so the
//! numbers are the plain way's, to the last bit.
use std::ops::Range;

/// Inputs whose weights are used for every vector before the next ones are read.
const BLOCK: usize = 32;

pub(crate) struct Layer {
    pub rows: usize,
    pub cols: usize,
    /// Input by input: `w[i * cols + j]` links input i to output j.
    pub w: Vec<f32>,
    pub b: Vec<f32>,
}

impl Layer {
    pub fn new(rows: usize, cols: usize, w: Vec<f32>, b: Vec<f32>) -> Layer {
        assert!(w.len() == rows * cols && b.len() == cols);
        Layer { rows, cols, w, b }
    }

    /// The outputs of `count` input vectors, which `x` holds one after another.
    pub fn run(&self, count: usize, x: &[f32]) -> Vec<f32> {
        self.add(&self.b, 0..self.rows, count, x)
    }

    /// `start` plus the products of some of the inputs, for `count` vectors of
    /// only those.
    pub fn add(&self, start: &[f32], inputs: Range<usize>, count: usize, x: &[f32]) -> Vec<f32> {
        assert!(start.len() == self.cols && x.len() == count * inputs.len());
        let weights = &self.w[inputs.start * self.cols..inputs.end * self.cols];
        let mut out = start.repeat(count);
        if weights.is_empty() || count == 0 {
            return out;
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            unsafe { add_avx2(weights, self.cols, x, inputs.len(), &mut out) };
            return out;
        }
        add_products(weights, self.cols, x, inputs.len(), &mut out);
        out
    }
}

/// The same for a processor with wider vectors, in a program that was not built
/// for it. No other instructions, so the numbers stay.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
fn add_avx2(weights: &[f32], cols: usize, x: &[f32], inputs: usize, out: &mut [f32]) {
    add_products(weights, cols, x, inputs, out);
}

/// Adds to the `cols` outputs of each vector in `x` its `inputs` numbers times
/// their weights.
#[inline(always)]
fn add_products(weights: &[f32], cols: usize, x: &[f32], inputs: usize, out: &mut [f32]) {
    for (k, block) in weights.chunks(BLOCK * cols).enumerate() {
        let nothing = (0.0, &block[..cols]);
        for (x, out) in x.chunks_exact(inputs).zip(out.chunks_exact_mut(cols)) {
            let (mut four, mut found) = ([nothing; 4], 0);
            for (x, row) in x[k * BLOCK..].iter().zip(block.chunks_exact(cols)) {
                // No branch here: the processor cannot guess which inputs are 0, and a
                // wrong guess costs more than the work in a small layer. A 0 is
                // overwritten by the next input, or adds nothing if it comes last.
                four[found] = (*x, row);
                found += usize::from(*x != 0.0);
                if found == 4 {
                    add_four(four, out);
                    (four, found) = ([nothing; 4], 0);
                }
            }
            if found > 0 {
                add_four(four, out);
            }
        }
    }
}

/// Adds four numbers times their weights to the outputs.
#[inline(always)]
fn add_four([a, b, c, d]: [(f32, &[f32]); 4], out: &mut [f32]) {
    let weights = a.1.iter().zip(b.1).zip(c.1.iter().zip(d.1));
    for (out, ((wa, wb), (wc, wd))) in out.iter_mut().zip(weights) {
        *out = *out + a.0 * wa + b.0 * wb + c.0 * wc + d.0 * wd;
    }
}

/// A unit of a hidden layer is never below zero.
pub(crate) fn relu(units: &mut [f32]) {
    units.iter_mut().for_each(|u| *u = u.max(0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers of all sizes and signs, some of them 0.
    fn numbers(seed: u32, count: usize) -> Vec<f32> {
        let mut k = seed;
        let mut next = || {
            k = k.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        (0..count)
            .map(|_| match next() {
                u if u < 0.2 => 0.0,
                u => (next() - 0.5) * 10f32.powf(4.0 * u - 2.0),
            })
            .collect()
    }

    fn layer(rows: usize, cols: usize) -> Layer {
        Layer::new(rows, cols, numbers(7, rows * cols), numbers(11, cols))
    }

    /// Input after input, as the training tools do it.
    fn plain(layer: &Layer, start: &[f32], inputs: Range<usize>, x: &[f32]) -> Vec<f32> {
        x.chunks_exact(inputs.len())
            .flat_map(|x| {
                let mut out = start.to_vec();
                for (i, x) in inputs.clone().zip(x) {
                    let row = &layer.w[i * layer.cols..(i + 1) * layer.cols];
                    out.iter_mut().zip(row).for_each(|(o, w)| *o += x * w);
                }
                out
            })
            .collect()
    }

    #[test]
    fn many_inputs_at_once_give_the_numbers_of_the_plain_way() {
        for (rows, cols) in [(1, 1), (7, 5), (8, 32), (40, 33), (65, 96), (130, 338)] {
            let layer = layer(rows, cols);
            for vectors in [1, 2, 3, 4, 8, 12] {
                let x = numbers(13 + vectors as u32, vectors * rows);
                let want = plain(&layer, &layer.b, 0..rows, &x);
                assert!(want.iter().any(|v| *v != 0.0));
                assert_eq!(
                    layer.run(vectors, &x),
                    want,
                    "{rows} x {cols}, {vectors} at once"
                );
            }
        }
    }

    /// `LeafNet`'s loader takes out units that do nothing, at times all of them.
    #[test]
    fn without_inputs_the_bias_is_left() {
        let empty = layer(0, 40);
        assert_eq!(empty.run(4, &[]), empty.b.repeat(4));
        assert!(layer(3, 0).run(2, &[1.0; 6]).is_empty());
        assert!(layer(3, 5).run(0, &[]).is_empty());
    }

    #[test]
    fn a_part_of_the_inputs_adds_to_what_there_is() {
        let layer = layer(50, 70);
        let start = numbers(17, 70);
        for inputs in [0..8, 8..50, 20..21] {
            let x = numbers(19, 5 * inputs.len());
            let want = plain(&layer, &start, inputs.clone(), &x);
            assert_eq!(layer.add(&start, inputs.clone(), 5, &x), want, "{inputs:?}");
        }
    }
}
