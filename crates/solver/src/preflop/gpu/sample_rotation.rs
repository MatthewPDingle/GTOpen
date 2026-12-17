//! Learning on a rotating share of the multiway samples (hidden test switch).
//!
//! Pots with three or more players are priced on 1,024 fixed sample deals.
//! With a rotation set, a learning pass prices them on `samples` of those
//! deals, a different window for every seat's update, and every check still
//! reads all 1,024. A window is whole batches of the original order, so each
//! deal is used equally often and the estimate of the full mean is unbiased.
//!
//! The kernels and the launch sequence are untouched: the sample tables on
//! the device are overwritten with a rotated copy before a seat's pass and
//! restored after the round, so every address a captured graph holds stays
//! valid. Results are deterministic for a given seed, but they are not the
//! digits of a full-sample solve.
use super::{
    super::multiway::{CoupledDeck, SAMPLES},
    *,
};

struct Tables {
    order: Vec<u32>,
    lower: Vec<u32>,
    upper: Vec<u32>,
    /// The static CDF layout's prefix, hand and offset tables for this order.
    packed: Option<(Vec<u32>, Vec<u32>, Vec<u32>)>,
}

pub(super) struct Rotation {
    samples: u32,
    rng: u64,
    /// One entry per window start (entry i starts at sample i * batch).
    tables: Vec<Tables>,
    /// The entry on the device now; 0 is the original order.
    current: usize,
}

impl Rotation {
    fn next(&mut self) -> usize {
        // SplitMix64, as the September experiment drew its offsets.
        self.rng = self.rng.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) % self.tables.len() as u64) as usize
    }
}

fn rotated(d: &CoupledDeck, shift: usize) -> CoupledDeck {
    let turn = |v: &[u32]| {
        let split = shift * NUM_CLASSES;
        v[split..].iter().chain(&v[..split]).copied().collect()
    };
    CoupledDeck {
        order: turn(&d.order),
        lower: turn(&d.lower),
        upper: turn(&d.upper),
    }
}

impl PreflopGpu {
    /// Learn on `samples` of the 1,024 multiway samples a pass, rotating;
    /// checks keep all of them. Call on a fresh engine, before the first round.
    pub fn learn_on_samples(
        &mut self,
        s: &PreflopSolver,
        samples: u32,
        seed: u64,
    ) -> Result<(), String> {
        let batch = self.mw_batch as usize;
        if self.use_multiway == 0 || self.mw_nterms == 0 {
            return Err("this game has no sampled multi-player pots".into());
        }
        if self.large.is_some() || self.icm.is_some() || self.rnr.is_some() {
            return Err(
                "sample rotation runs on the normal plan without ICM or the trust dial".into(),
            );
        }
        if self.sp_nterms > 0 || self.sp_ncoupled > 0 {
            return Err("sample rotation does not cover side pots yet".into());
        }
        if self.warmed || self.learning_graphs.iter().any(|g| g.is_some()) {
            return Err("set sample rotation before the first round".into());
        }
        #[cfg(feature = "preflop-research")]
        if self.research.is_some() || !self.exact_reuse_compatible() {
            return Err("sample rotation cannot be combined with a research experiment".into());
        }
        let samples_usize = samples as usize;
        if batch == 0
            || SAMPLES % batch != 0
            || samples_usize % batch != 0
            || samples_usize == 0
            || samples_usize >= SAMPLES
        {
            return Err(format!(
                "sample rotation needs whole batches: {samples} samples, batch {batch}"
            ));
        }
        let deck = s.multiway.as_ref().ok_or("sample tables missing")?;
        let stride = self.static_cdf.as_ref().map(|k| k.stride);
        let mut tables = Vec::with_capacity(SAMPLES / batch);
        for start in (0..SAMPLES).step_by(batch) {
            let d = rotated(deck, start);
            let packed = match stride {
                Some(stride) => {
                    let (prefix, hand, offsets, needed) = static_cdf::host_tables(&d, batch);
                    // Windows are whole original batches, so no row can outgrow its slot.
                    if needed > stride {
                        return Err("sample rotation: a rotated batch outgrows the CDF rows".into());
                    }
                    Some((prefix, hand, offsets))
                }
                None => None,
            };
            tables.push(Tables {
                order: d.order,
                lower: d.lower,
                upper: d.upper,
                packed,
            });
        }
        self.rotation = Some(Rotation {
            samples,
            rng: seed,
            tables,
            current: 0,
        });
        Ok(())
    }

    /// Samples a learning pass uses (1,024 unless a rotation is set).
    pub fn learning_samples(&self) -> u32 {
        self.rotation.as_ref().map_or(SAMPLES as u32, |r| r.samples)
    }

    /// Before a seat's learning pass: the next window. Otherwise: all samples
    /// in their original order, as every check and download expects.
    pub(super) fn rotate_samples(&mut self, learning: bool) -> Result<(), String> {
        let Some(r) = self.rotation.as_mut() else {
            return Ok(());
        };
        let index = if learning { r.next() } else { 0 };
        self.mw_samples = if learning { r.samples } else { SAMPLES as u32 };
        if index == r.current {
            return Ok(());
        }
        let t = &r.tables[index];
        self.stream
            .memcpy_htod(&t.order, &mut self.d_mw_order)
            .map_err(e)?;
        self.stream
            .memcpy_htod(&t.lower, &mut self.d_mw_lower)
            .map_err(e)?;
        self.stream
            .memcpy_htod(&t.upper, &mut self.d_mw_upper)
            .map_err(e)?;
        if let (Some(k), Some((prefix, hand, offsets))) = (self.static_cdf.as_mut(), &t.packed) {
            self.stream.memcpy_htod(prefix, &mut k.prefix).map_err(e)?;
            self.stream.memcpy_htod(hand, &mut k.hand).map_err(e)?;
            self.stream
                .memcpy_htod(offsets, &mut k.offsets)
                .map_err(e)?;
        }
        // The host tables outlive the copy, but a pass must not start on a half-written table.
        self.stream.synchronize().map_err(e)?;
        r.current = index;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rotated_deck_is_the_same_samples_in_turned_order() {
        let d = CoupledDeck::shared();
        for shift in [0usize, 32, 512, 992] {
            let r = rotated(&d, shift);
            for i in [0usize, 1, 31, 32, 1023] {
                let from = (i + shift) % SAMPLES;
                for (turned, original) in [
                    (&r.order, &d.order),
                    (&r.lower, &d.lower),
                    (&r.upper, &d.upper),
                ] {
                    assert_eq!(
                        turned[i * NUM_CLASSES..(i + 1) * NUM_CLASSES],
                        original[from * NUM_CLASSES..(from + 1) * NUM_CLASSES]
                    );
                }
            }
        }
    }

    #[test]
    fn whole_batch_windows_fit_the_original_cdf_rows() {
        let d = CoupledDeck::shared();
        let (_, _, _, stride) = static_cdf::host_tables(&d, 32);
        for start in (0..SAMPLES).step_by(32) {
            let (prefix, hand, offsets, needed) = static_cdf::host_tables(&rotated(&d, start), 32);
            assert!(needed <= stride);
            assert_eq!(prefix.len(), SAMPLES * (NUM_CLASSES + 1));
            assert_eq!(hand.len(), SAMPLES * NUM_CLASSES);
            assert_eq!(offsets.len(), SAMPLES + 1);
        }
    }

    #[test]
    fn every_window_start_is_drawn() {
        let mut r = Rotation {
            samples: 64,
            rng: 1,
            tables: (0..32)
                .map(|_| Tables {
                    order: vec![],
                    lower: vec![],
                    upper: vec![],
                    packed: None,
                })
                .collect(),
            current: 0,
        };
        let mut seen = [0u32; 32];
        for _ in 0..3200 {
            seen[r.next()] += 1;
        }
        assert!(seen.iter().all(|&n| n > 50 && n < 150), "{seen:?}");
    }
}
