//! Learning on a rotating share of the multiway samples (hidden test switch).
//!
//! Pots with three or more players are priced on 1,024 fixed sample deals.
//! With a rotation set, a learning pass prices them on `samples` of those
//! deals, a different window for every seat's update, and every check still
//! reads all 1,024. A window is a run of the original order, so each deal is
//! used equally often and the estimate of the full mean is unbiased.
//!
//! It works the same in every plan: the kernels take the sample count and
//! read the sample tables from the front, whether they price the whole tree at
//! once, a part at a time (large_game.rs), pots with side pots or tournament
//! payouts (whose coefficients come from the ranges, not from the samples).
//!
//! The kernels and the launch sequence are untouched: an immutable copy of the
//! original 1,024-sample tables stays resident on the device (~3.5 MB VRAM),
//! and before a seat's pass only the active `samples` window (e.g. 64 deals,
//! ~217 KB) is copied asynchronously device-to-device on the same stream into
//! the front of the live tables, so every address a captured graph holds stays
//! valid with zero PCIe traffic and zero host-device sync barriers. Checks and
//! `set_rotating(false)` restore those front `samples` slots to window 0
//! device-to-device; the remaining `1024 - samples` entries are never touched.
//! The window is a function of the seed, the round and the seat, so a solve
//! gives the same digits whether it runs in one go or is stopped and picked up
//! by a new engine. They are not the digits of a full-sample solve.
use super::{super::multiway::SAMPLES, *};

struct OrigPacked {
    prefix: CudaSlice<u32>,
    hand: CudaSlice<u32>,
    /// Window-0 offsets (`SAMPLES + 1` entries) kept on host so ramping
    /// between sample counts can rebuild `window_offsets`.
    orig_offsets: Vec<u32>,
    /// Packed per-window prefix offsets: window `w` occupies
    /// `[w * (samples + 1) .. (w + 1) * (samples + 1)]`.
    window_offsets: CudaSlice<u32>,
}

/// What the app learns on where the rotation applies (measured 2026-12-17 on
/// a six-max 100 bb game: rounds 3.7 times cheaper, same closeness to a long
/// reference solve round for round).
pub const LEARN_SAMPLES: u32 = 64;
/// The app's seed: results must not depend on the day or the machine.
pub const LEARN_SEED: u64 = 90211;
/// The app rotates while the last check's total gap (bb) is at or above this
/// and learns on every sample while it is under (`set_rotating`). A share of
/// the samples is noise that a nearly solved game cannot average away: on a
/// six-max 100 bb game without Leafnet, 64 samples stood at 0.0023 bb after
/// 400 rounds where every sample stood at 0.0005, and in time the two crossed
/// near 0.003. Above this level the rotating rounds were ahead in every test.
/// The rule goes both ways: a Leafnet game can read low at its first check and
/// jump at the first refresh of the flop values, and it then rotates again.
pub const ROTATE_ABOVE_GAP: f64 = crate::check_plan::SWITCH_GAP;
/// Staged multiway sample count for the given total BR gap (bb):
/// `>= 0.015 -> 32`, `>= 0.006 -> 64`, `>= 0.003 -> 128`,
/// `>= 0.0015 -> 256`, `>= 0.0008 -> 512`, `< 0.0008 -> 1,024`.
pub const MIN_SAMPLES: u32 = 32;
pub const MIN_ABOVE_GAP: f64 = 0.015;
pub const STAGE_64_ABOVE_GAP: f64 = 0.006;
pub const STAGE_128_ABOVE_GAP: f64 = 0.003;
pub const STAGE_256_ABOVE_GAP: f64 = 0.0015;
pub const STAGE_512_ABOVE_GAP: f64 = 0.0008;

pub fn samples_for_gap(gap: f64) -> u32 {
    if gap >= MIN_ABOVE_GAP {
        MIN_SAMPLES
    } else if gap >= STAGE_64_ABOVE_GAP {
        LEARN_SAMPLES
    } else if gap >= STAGE_128_ABOVE_GAP {
        128
    } else if gap >= STAGE_256_ABOVE_GAP {
        256
    } else if gap >= STAGE_512_ABOVE_GAP {
        512
    } else {
        SAMPLES as u32
    }
}

/// Windows start at every `WINDOW_STEP`th sample, whatever the batch: a solve
/// rotates over the same deals in every plan.
const WINDOW_STEP: usize = 32;
const WINDOWS: usize = SAMPLES / WINDOW_STEP;

/// Whether windows are made of whole batches of `batch` samples, which the
/// packed CDF rows need.
pub(super) fn whole_batches(batch: usize) -> bool {
    batch != 0 && WINDOW_STEP % batch == 0
}

pub(super) struct Rotation {
    samples: u32,
    seed: u64,
    /// Immutable device backup of window 0 (the original 1,024-sample order).
    orig_order: CudaSlice<u32>,
    orig_lower: CudaSlice<u32>,
    orig_upper: CudaSlice<u32>,
    /// Immutable device backup for the static CDF layout, when active.
    orig_packed: Option<OrigPacked>,
    /// The window currently occupying slots `0..samples` on the device; 0 is
    /// the original order.
    current: usize,
    /// Off: learning passes use every sample until it is switched on again.
    on: bool,
}

/// The window of `samples` deals for a seat's update, as a multiple of
/// `WINDOW_STEP`. A seat walks disjoint blocks that cover all 1,024 deals once
/// per cycle of `SAMPLES / samples` rounds, in an order shuffled for every
/// cycle, so no deal waits while others repeat. A size that does not divide
/// `SAMPLES` draws any window.
fn window_index(seed: u64, samples: usize, round: u32, seat: i32) -> usize {
    let divides = SAMPLES % samples == 0;
    let blocks = if divides { SAMPLES / samples } else { 1 };
    let (cycle, at) = (round as usize / blocks, round as usize % blocks);
    let key = if divides { cycle as u64 } else { round as u64 };
    let mut z = seed
        .wrapping_add((key << 8 | (seat as u64 & 0xff)).wrapping_mul(0x9e3779b97f4a7c15))
        .wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^= z >> 31;
    if !divides {
        return (z % WINDOWS as u64) as usize;
    }
    // `blocks` is a power of two here, so an odd stride visits each block once.
    let first = z as usize % blocks;
    let stride = (z >> 32) as usize | 1;
    let block = (first + stride.wrapping_mul(at)) % blocks;
    block * (samples / WINDOW_STEP)
}

impl Rotation {
    /// The window of seat `seat`'s update in round `round`.
    fn window(&self, round: u32, seat: i32) -> usize {
        window_index(self.seed, self.samples as usize, round, seat)
    }
}

/// Build the per-window packed CDF offsets (`windows * (samples + 1)` u32s)
/// from window 0's `orig_offsets` (`SAMPLES + 1` entries), returning the
/// offsets buffer and the widest batch across all windows.
fn build_window_offsets(orig_offsets: &[u32], batch: usize, samples: usize) -> (Vec<u32>, u32) {
    debug_assert_eq!(orig_offsets.len(), SAMPLES + 1);
    let mut out = Vec::with_capacity(WINDOWS * (samples + 1));
    let mut max_batch = 0u32;
    for w in 0..WINDOWS {
        let shift = w * WINDOW_STEP;
        let base = out.len();
        let mut acc = 0u32;
        out.push(0);
        for i in 0..samples {
            let s = (shift + i) % SAMPLES;
            acc += orig_offsets[s + 1] - orig_offsets[s];
            out.push(acc);
        }
        for b in (0..samples).step_by(batch) {
            max_batch = max_batch.max(out[base + b + batch] - out[base + b]);
        }
    }
    (out, max_batch)
}

fn dup_dtod(stream: &Arc<CudaStream>, src: &CudaSlice<u32>) -> Result<CudaSlice<u32>, String> {
    // The packed side-pot writer carries the order in its prefix map,
    // and both readers use only the packed hand and offset tables.
    if src.is_empty() {
        return stream.null().map_err(e);
    }
    let mut dst = stream.alloc_zeros::<u32>(src.len()).map_err(e)?;
    stream.memcpy_dtod(src, &mut dst).map_err(e)?;
    Ok(dst)
}

/// Copy `samples` rows of `row_len` u32s starting at row `shift` (wrapping
/// around `SAMPLES`) from `src` into the front of `dst` on `stream`.
fn copy_window_dtod(
    stream: &Arc<CudaStream>,
    src: &CudaSlice<u32>,
    dst: &mut CudaSlice<u32>,
    shift: usize,
    samples: usize,
    row_len: usize,
) -> Result<(), String> {
    if src.is_empty() {
        debug_assert!(dst.is_empty());
        return Ok(());
    }
    let first = (SAMPLES - shift).min(samples);
    let n1 = first * row_len;
    let s1 = shift * row_len;
    stream
        .memcpy_dtod(&src.slice(s1..s1 + n1), &mut dst.slice_mut(0..n1))
        .map_err(e)?;
    if first < samples {
        let n2 = (samples - first) * row_len;
        stream
            .memcpy_dtod(&src.slice(0..n2), &mut dst.slice_mut(n1..n1 + n2))
            .map_err(e)?;
    }
    Ok(())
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
        if self.use_multiway == 0 || self.mw_nterms + self.sp_ncoupled == 0 {
            return Err("this game has no sampled multi-player pots".into());
        }
        if self.rnr.is_some() {
            return Err("sample rotation does not cover the trust dial".into());
        }
        if self.warmed || self.learning_graphs.iter().any(|g| g.is_some()) {
            return Err("set sample rotation before the first round".into());
        }
        #[cfg(feature = "preflop-research")]
        if self.research.is_some() || !self.compact_cdf_compatible() {
            return Err("sample rotation cannot be combined with a research experiment".into());
        }
        let samples_usize = samples as usize;
        if batch == 0
            || samples_usize == 0
            || samples_usize >= SAMPLES
            || samples_usize % WINDOW_STEP != 0
        {
            return Err(format!(
                "sample rotation takes whole steps of {WINDOW_STEP} samples, not {samples}"
            ));
        }
        // The packed CDF rows are sized for the original batches, so there a
        // window must be made of those.
        if self.static_cdf.is_some() && !whole_batches(batch) {
            return Err(format!(
                "sample rotation needs whole batches in the packed plan, not batches of {batch}"
            ));
        }
        let deck = s.multiway.as_ref().ok_or("sample tables missing")?;
        let orig_order = dup_dtod(&self.stream, &self.d_mw_order)?;
        let orig_lower = dup_dtod(&self.stream, &self.d_mw_lower)?;
        let orig_upper = dup_dtod(&self.stream, &self.d_mw_upper)?;
        let orig_packed = match self.static_cdf.as_ref() {
            Some(k) => {
                let (_, _, orig_offsets, _) = static_cdf::host_tables(deck, batch);
                let (window_offsets, needed) =
                    build_window_offsets(&orig_offsets, batch, samples_usize);
                // Windows are whole original batches, so no row can outgrow its slot.
                if needed > k.stride {
                    return Err("sample rotation: a rotated batch outgrows the CDF rows".into());
                }
                Some(OrigPacked {
                    prefix: dup_dtod(&self.stream, &k.prefix)?,
                    hand: dup_dtod(&self.stream, &k.hand)?,
                    orig_offsets,
                    window_offsets: self.stream.clone_htod(&window_offsets).map_err(e)?,
                })
            }
            None => None,
        };
        self.rotation = Some(Rotation {
            samples,
            seed,
            orig_order,
            orig_lower,
            orig_upper,
            orig_packed,
            current: 0,
            on: true,
        });
        Ok(())
    }

    /// Learn on the rotating share (`true`) or on every sample (`false`) from
    /// the next round on. Nothing happens without a rotation or when it is
    /// already so. The learning graphs hold the batch count, so they are
    /// captured again.
    pub fn set_rotating(&mut self, on: bool) -> Result<(), String> {
        if self.rotation.as_ref().is_none_or(|r| r.on == on) {
            return Ok(());
        }
        self.rotate_samples(None)?;
        if let Some(r) = self.rotation.as_mut() {
            r.on = on;
        }
        for graph in &mut self.learning_graphs {
            *graph = None;
        }
        Ok(())
    }

    /// Change the active learning sample count (`samples` must be a multiple
    /// of `WINDOW_STEP` in `32..1024`, or `1024` to use all samples). Restores
    /// window 0 over the previous sample slots before switching and invalidates
    /// captured learning graphs so they re-capture with the new count.
    pub fn set_learning_samples(&mut self, samples: u32) -> Result<(), String> {
        if self.rotation.is_none() {
            return Ok(());
        }
        if samples == SAMPLES as u32 {
            return self.set_rotating(false);
        }
        let samples_usize = samples as usize;
        if samples_usize == 0 || samples_usize >= SAMPLES || samples_usize % WINDOW_STEP != 0 {
            return Err(format!(
                "sample rotation takes whole steps of {WINDOW_STEP} samples, not {samples}"
            ));
        }
        if self
            .rotation
            .as_ref()
            .is_some_and(|r| r.on && r.samples == samples)
        {
            return Ok(());
        }
        self.rotate_samples(None)?;
        let batch = self.mw_batch as usize;
        let new_offsets =
            if let (Some(k), Some(r)) = (self.static_cdf.as_ref(), self.rotation.as_ref()) {
                if let Some(orig) = r.orig_packed.as_ref() {
                    let (window_offsets, needed) =
                        build_window_offsets(&orig.orig_offsets, batch, samples_usize);
                    if needed > k.stride {
                        return Err("sample rotation: a rotated batch outgrows the CDF rows".into());
                    }
                    Some(self.stream.clone_htod(&window_offsets).map_err(e)?)
                } else {
                    None
                }
            } else {
                None
            };
        if let Some(r) = self.rotation.as_mut() {
            if let (Some(orig), Some(buf)) = (r.orig_packed.as_mut(), new_offsets) {
                orig.window_offsets = buf;
            }
            r.samples = samples;
            r.on = true;
            r.current = 0;
        }
        for graph in &mut self.learning_graphs {
            *graph = None;
        }
        Ok(())
    }

    /// Whether a rotation is set up (`learn_on_samples` accepted the game).
    pub fn can_rotate(&self) -> bool {
        self.rotation.is_some()
    }

    /// Whether learning passes use a rotating share of the samples now.
    pub fn rotating(&self) -> bool {
        self.rotation.as_ref().is_some_and(|r| r.on)
    }

    /// Samples a learning pass uses now (1,024 unless a rotation is on).
    pub fn learning_samples(&self) -> u32 {
        self.rotation
            .as_ref()
            .filter(|r| r.on)
            .map_or(SAMPLES as u32, |r| r.samples)
    }

    /// Before a seat's learning pass (`Some((round, seat))`): copy its active
    /// `samples` window into slots `0..samples` device-to-device on `self.stream`.
    /// Otherwise (`None`): restore slots `0..samples` to window 0 so checks and
    /// non-rotated passes see all 1,024 samples in their original order.
    pub(super) fn rotate_samples(&mut self, learning: Option<(u32, i32)>) -> Result<(), String> {
        let Some(r) = self.rotation.as_ref() else {
            return Ok(());
        };
        let window = learning
            .filter(|_| r.on)
            .map(|(round, seat)| r.window(round, seat));
        self.put_window(window)
    }

    /// Price multi-player pots on window `Some(w)`, or on every sample (`None`).
    fn put_window(&mut self, window: Option<usize>) -> Result<(), String> {
        let Some(r) = self.rotation.as_mut() else {
            return Ok(());
        };
        let index = window.unwrap_or(0);
        self.mw_samples = if window.is_some() {
            r.samples
        } else {
            SAMPLES as u32
        };
        if index == r.current {
            return Ok(());
        }
        let shift = index * WINDOW_STEP;
        let samples = r.samples as usize;
        copy_window_dtod(
            &self.stream,
            &r.orig_order,
            &mut self.d_mw_order,
            shift,
            samples,
            NUM_CLASSES,
        )?;
        copy_window_dtod(
            &self.stream,
            &r.orig_lower,
            &mut self.d_mw_lower,
            shift,
            samples,
            NUM_CLASSES,
        )?;
        copy_window_dtod(
            &self.stream,
            &r.orig_upper,
            &mut self.d_mw_upper,
            shift,
            samples,
            NUM_CLASSES,
        )?;
        if let (Some(k), Some(orig)) = (self.static_cdf.as_mut(), r.orig_packed.as_ref()) {
            copy_window_dtod(
                &self.stream,
                &orig.prefix,
                &mut k.prefix,
                shift,
                samples,
                NUM_CLASSES + 1,
            )?;
            copy_window_dtod(
                &self.stream,
                &orig.hand,
                &mut k.hand,
                shift,
                samples,
                NUM_CLASSES,
            )?;
            let stride = samples + 1;
            let off_start = index * stride;
            self.stream
                .memcpy_dtod(
                    &orig.window_offsets.slice(off_start..off_start + stride),
                    &mut k.offsets.slice_mut(0..stride),
                )
                .map_err(e)?;
        }
        r.current = index;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::multiway::CoupledDeck;
    use super::*;

    fn rotated(d: &CoupledDeck, shift: usize) -> CoupledDeck {
        let turn = |v: &[u32]| {
            let split = shift * NUM_CLASSES;
            v[split..].iter().chain(&v[..split]).copied().collect()
        };
        CoupledDeck::with_tables(turn(&d.order), turn(&d.lower), turn(&d.upper))
    }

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
        let (orig_prefix, orig_hand, orig_offsets, stride) = static_cdf::host_tables(&d, 32);
        // What `copy_window_dtod` puts in the front of a live table: `samples`
        // rows of the original from row `shift` on, wrapping at the end.
        let window_rows = |orig: &[u32], shift: usize, row: usize| -> Vec<u32> {
            (0..64)
                .flat_map(|i| {
                    let at = (shift + i) % SAMPLES * row;
                    orig[at..at + row].iter().copied()
                })
                .collect()
        };
        let (window_offsets, needed) = build_window_offsets(&orig_offsets, 32, 64);
        assert!(needed <= stride);
        for (w, start) in (0..SAMPLES).step_by(32).enumerate() {
            let (prefix, hand, offsets, rot_needed) =
                static_cdf::host_tables(&rotated(&d, start), 32);
            assert!(rot_needed <= stride);
            assert_eq!(prefix.len(), SAMPLES * (NUM_CLASSES + 1));
            assert_eq!(hand.len(), SAMPLES * NUM_CLASSES);
            assert_eq!(offsets.len(), SAMPLES + 1);
            // Device-side per-window offsets must match full rotated host tables
            // on the active 0..65 prefix (including the wrap-around window 992).
            let got = &window_offsets[w * 65..(w + 1) * 65];
            assert_eq!(got, &offsets[..65], "window {w} (shift {start})");
            // A sample's prefix and hand rows do not depend on where it sits,
            // so the copied rows are the rotated tables' own first rows.
            assert_eq!(
                window_rows(&orig_prefix, start, NUM_CLASSES + 1),
                &prefix[..64 * (NUM_CLASSES + 1)],
                "prefix rows, window {w}"
            );
            assert_eq!(
                window_rows(&orig_hand, start, NUM_CLASSES),
                &hand[..64 * NUM_CLASSES],
                "hand rows, window {w}"
            );
        }
        // Restoring window 0 over 0..65 leaves the original table identical.
        assert_eq!(&window_offsets[..65], &orig_offsets[..65]);
    }

    fn four_seats() -> PreflopSolver {
        let cfg: crate::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions":["CO","BTN","SB","BB"],"stack":5.0,"posts":[0.0,0.0,0.5,1.0],
            "limp":true,"open_raises":[2.0],"raise_mults":[3.0],"max_raises":1,
            "add_allin":false,"rake_pct":5.0,"rake_cap":1.0,"realization":"raw"
        }))
        .unwrap();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
        let bytes = std::fs::read(path).expect("the equity cache");
        let eq = Arc::new(crate::preflop::equity::EquityTable::load_or_build(
            path,
            u32::from_le_bytes(bytes[..4].try_into().unwrap()),
        ));
        PreflopSolver::new(cfg, eq).unwrap()
    }

    /// Games the rotation runs on beside `four_seats`: side pots (with
    /// blockers), and tournament payouts with side pots and without (with
    /// blockers).
    fn other_games() -> Vec<(&'static str, PreflopSolver)> {
        let eq = Arc::new(crate::preflop::equity::EquityTable::build(300));
        let mut side = side_pot_tests::configs().remove(1);
        side.card_removal = true;
        let mut icm = icm_tests::configs();
        icm[2].card_removal = true;
        [
            ("side pots", side),
            ("payouts, side pots", icm[1].clone()),
            ("payouts, equal stacks", icm[2].clone()),
        ]
        .into_iter()
        .map(|(name, cfg)| (name, PreflopSolver::new(cfg, eq.clone()).unwrap()))
        .collect()
    }

    /// The four-seat game once more, worked through in parts.
    fn rotating_in_parts(s: &PreflopSolver) -> PreflopGpu {
        let mut g = PreflopGpu::new_large_pinned(s, 2000, Some(8), None).unwrap();
        g.learn_on_samples(s, LEARN_SAMPLES, LEARN_SEED).unwrap();
        g
    }

    fn rotating(s: &PreflopSolver) -> PreflopGpu {
        let (mut g, _) = PreflopGpu::new_throughput(s, 2000).unwrap();
        g.learn_on_samples(s, 64, LEARN_SEED).unwrap();
        assert_eq!(g.learning_samples(), 64);
        g
    }

    /// Needs a card. The mean over every window is the value on every sample,
    /// for each kind of pot the samples price: no kind is left out of a
    /// window, and none is counted over the wrong number of samples.
    #[test]
    fn the_windows_together_are_every_sample() {
        let games = other_games().into_iter().chain([("one pot", four_seats())]);
        for (name, mut s) in games {
            let mut g = rotating(&s);
            assert_eq!(name.contains("side pots"), g.sp_ncoupled > 0, "{name}");
            assert_eq!(name.contains("payouts"), g.icm.is_some(), "{name}");
            for _ in 0..3 {
                g.iterate(&mut s).unwrap();
            }
            g.put_window(None).unwrap();
            g.down(1, -1).unwrap();
            let largest = s.nodes.iter().map(|nd| nd.pot).fold(0.0, f64::max) as f32;
            for p in 0..s.n as i32 {
                let priced = |g: &mut PreflopGpu, window: Option<usize>| {
                    g.put_window(window).unwrap();
                    g.terminals(p).unwrap();
                    g.stream.clone_dtoh(&g.d_val).unwrap()
                };
                let every = priced(&mut g, None);
                let mut mean = vec![0f64; every.len()];
                let mut moved = 0f32;
                for w in 0..WINDOWS {
                    for ((sum, v), full) in mean.iter_mut().zip(priced(&mut g, Some(w))).zip(&every)
                    {
                        *sum += v as f64 / WINDOWS as f64;
                        moved = moved.max((v - full).abs());
                    }
                }
                assert!(moved > 0.01, "{name}, seat {p}: a window changed nothing");
                for (i, (m, full)) in mean.iter().zip(&every).enumerate() {
                    assert!(
                        (m - *full as f64).abs() < 2e-6 * (1.0 + largest as f64),
                        "{name}, seat {p}, value {i}: windows {m}, every sample {full}"
                    );
                }
            }
        }
    }

    /// Needs a card. Side pots and tournament payouts: a rotated solve reads
    /// every sample in its checks, agrees with the processor, comes out the
    /// same in one go or in parts, and gets as close as a full-sample one.
    #[test]
    fn side_pots_and_payouts_solve_on_a_rotating_share() {
        let gap = |ge: &(Vec<f64>, Vec<f64>)| ge.0.iter().sum::<f64>();
        for (name, start) in other_games() {
            let fresh = || PreflopSolver::new(start.cfg.clone(), start.eq.clone()).unwrap();
            let mut s = fresh();
            let mut g = rotating(&s);
            for _ in 0..40 {
                g.iterate(&mut s).unwrap();
            }
            let rotated = g.gaps_and_evs().unwrap();
            g.sync_to_cpu(&mut s).unwrap();
            drop(g);
            let (mut again, _) = PreflopGpu::new_throughput(&s, 2000).unwrap();
            assert_eq!(again.gaps_and_evs().unwrap(), rotated, "{name}");
            drop(again);
            let cpu = s.gaps_and_evs();
            for (a, b) in rotated
                .0
                .iter()
                .chain(&rotated.1)
                .zip(cpu.0.iter().chain(&cpu.1))
            {
                assert!((a - b).abs() < 1e-3, "{name}: card {a}, processor {b}");
            }

            let mut parts = fresh();
            for rounds in [15, 25] {
                let mut g = rotating(&parts);
                for _ in 0..rounds {
                    g.iterate(&mut parts).unwrap();
                }
                g.sync_to_cpu(&mut parts).unwrap();
            }
            assert!(parts.arena_snapshot() == s.arena_snapshot(), "{name}");

            let mut full = fresh();
            let (mut g, _) = PreflopGpu::new_throughput(&full, 2000).unwrap();
            for _ in 0..40 {
                g.iterate(&mut full).unwrap();
            }
            let every = gap(&g.gaps_and_evs().unwrap());
            println!(
                "{name}: gap after 40 rounds {:.5} rotating, {every:.5} on every sample",
                gap(&rotated)
            );
            assert!(gap(&rotated) < 1.5 * every + 0.02, "{name}");
        }
    }

    /// Needs a card. In parts, too, a check reads every sample and the rounds
    /// give the same solve as one that ran through.
    #[test]
    fn a_game_in_parts_rotates_and_checks_on_every_sample() {
        let mut s = four_seats();
        let mut g = rotating_in_parts(&s);
        assert!(g.large_game().is_some());
        for _ in 0..7 {
            g.iterate(&mut s).unwrap();
        }
        let rotated = g.gaps_and_evs().unwrap();
        g.sync_to_cpu(&mut s).unwrap();
        drop(g);
        let mut fresh = PreflopGpu::new_large_pinned(&s, 2000, Some(8), None).unwrap();
        assert_eq!(fresh.learning_samples(), SAMPLES as u32);
        assert_eq!(fresh.gaps_and_evs().unwrap(), rotated);
        drop(fresh);
        let mut parts = four_seats();
        for rounds in [3, 4] {
            let mut g = rotating_in_parts(&parts);
            for _ in 0..rounds {
                g.iterate(&mut parts).unwrap();
            }
            g.sync_to_cpu(&mut parts).unwrap();
        }
        assert!(parts.arena_snapshot() == s.arena_snapshot());
    }

    /// Needs a card. A check after rotated rounds reads every sample in the
    /// original order: a fresh full-sample engine on the same strategies agrees.
    #[test]
    fn checks_after_rotated_rounds_read_every_sample() {
        let mut s = four_seats();
        let mut g = rotating(&s);
        for _ in 0..7 {
            g.iterate(&mut s).unwrap();
        }
        let rotated = g.gaps_and_evs().unwrap();
        // a second check replays the captured graph: still every sample
        assert_eq!(g.gaps_and_evs().unwrap(), rotated);
        g.sync_to_cpu(&mut s).unwrap();
        drop(g);
        let (mut fresh, _) = PreflopGpu::new_throughput(&s, 2000).unwrap();
        assert_eq!(fresh.learning_samples(), SAMPLES as u32);
        assert_eq!(fresh.gaps_and_evs().unwrap(), rotated);
        let (cpu_gaps, cpu_evs) = s.gaps_and_evs();
        for (a, b) in rotated
            .0
            .iter()
            .chain(&rotated.1)
            .zip(cpu_gaps.iter().chain(&cpu_evs))
        {
            assert!((a - b).abs() < 1e-4, "{a} {b}");
        }
    }

    /// Needs a card. Stopped and picked up by a new engine, a solve ends on the
    /// same digits as one that ran through; and they are not a full-sample solve's.
    #[test]
    fn a_rotated_solve_is_the_same_in_one_go_or_in_parts() {
        let mut through = four_seats();
        let mut g = rotating(&through);
        for _ in 0..6 {
            g.iterate(&mut through).unwrap();
        }
        g.sync_to_cpu(&mut through).unwrap();
        drop(g);

        let mut parts = four_seats();
        let mut g = rotating(&parts);
        for _ in 0..2 {
            g.iterate(&mut parts).unwrap();
        }
        // an interrupted round changes nothing that the next one does not redo
        let mut counter = parts.iteration;
        assert!(!g
            .try_iterate_counter(&mut counter, Some(&AtomicBool::new(true)))
            .unwrap());
        assert_eq!(counter, parts.iteration);
        g.iterate(&mut parts).unwrap();
        g.sync_to_cpu(&mut parts).unwrap();
        drop(g);
        let mut g = rotating(&parts);
        for _ in 0..3 {
            g.iterate(&mut parts).unwrap();
        }
        g.sync_to_cpu(&mut parts).unwrap();
        drop(g);
        assert_eq!(parts.iteration, through.iteration);
        assert_eq!(parts.arena_snapshot(), through.arena_snapshot());

        let mut full = four_seats();
        let (mut g, _) = PreflopGpu::new_throughput(&full, 2000).unwrap();
        for _ in 0..6 {
            g.iterate(&mut full).unwrap();
        }
        g.sync_to_cpu(&mut full).unwrap();
        assert_ne!(full.arena_snapshot(), through.arena_snapshot());
    }

    /// Needs a card. Rotated rounds get a game close, and the app's rule (every
    /// sample once a check is under ROTATE_ABOVE_GAP) then solves it as far as
    /// a full-sample solve of the same length. Rotation alone would not: this
    /// small game stood at 0.005 bb after 60 rotated rounds, 0.0001 after 60 full.
    #[test]
    fn rotated_rounds_then_every_sample_converge_like_full_ones() {
        let total = |g: &mut PreflopGpu| g.gaps_and_evs().unwrap().0.iter().sum::<f64>();
        let mut s = four_seats();
        let (mut full, _) = PreflopGpu::new_throughput(&s, 2000).unwrap();
        for _ in 0..120 {
            full.iterate(&mut s).unwrap();
        }
        let full_gap = total(&mut full);
        drop(full);

        let mut s = four_seats();
        let mut g = rotating(&s);
        let mut switched_at = None;
        for round in 1..=120 {
            g.iterate(&mut s).unwrap();
            if round % 20 == 0 && switched_at.is_none() {
                let gap = total(&mut g);
                assert!(gap < 0.5, "round {round}: {gap}");
                if gap < ROTATE_ABOVE_GAP {
                    g.set_rotating(false).unwrap();
                    assert!(!g.rotating() && g.can_rotate());
                    switched_at = Some(round);
                }
            }
        }
        let switched_at = switched_at.expect("the rotated rounds never got under the switch level");
        assert!(switched_at <= 80, "switched at {switched_at}");
        let gap = total(&mut g);
        assert!(
            gap < 4.0 * full_gap + 0.0005,
            "full {full_gap} rotated-then-full {gap}"
        );
    }

    /// Needs a card. Switched off, a round is exactly a full-sample round, and
    /// switched on again exactly a rotated one: a fresh engine on the same
    /// state does the same both times.
    #[test]
    fn switched_rounds_are_what_a_fresh_engine_does() {
        let mut kept = four_seats();
        let mut g = rotating(&kept);
        for _ in 0..5 {
            g.iterate(&mut kept).unwrap();
        }
        g.set_rotating(false).unwrap();
        assert_eq!(g.learning_samples(), SAMPLES as u32);
        for _ in 0..3 {
            g.iterate(&mut kept).unwrap();
        }
        let off = g.gaps_and_evs().unwrap();
        g.sync_to_cpu(&mut kept).unwrap();
        let off_arena = kept.arena_snapshot();
        g.set_rotating(true).unwrap();
        assert_eq!(g.learning_samples(), LEARN_SAMPLES);
        for _ in 0..3 {
            g.iterate(&mut kept).unwrap();
        }
        let on = g.gaps_and_evs().unwrap();
        g.sync_to_cpu(&mut kept).unwrap();
        drop(g);

        let mut fresh = four_seats();
        let mut g = rotating(&fresh);
        for _ in 0..5 {
            g.iterate(&mut fresh).unwrap();
        }
        g.sync_to_cpu(&mut fresh).unwrap();
        drop(g);
        let (mut g, _) = PreflopGpu::new_throughput(&fresh, 2000).unwrap();
        for _ in 0..3 {
            g.iterate(&mut fresh).unwrap();
        }
        assert_eq!(g.gaps_and_evs().unwrap(), off);
        g.sync_to_cpu(&mut fresh).unwrap();
        assert_eq!(fresh.arena_snapshot(), off_arena);
        drop(g);
        let mut g = rotating(&fresh);
        for _ in 0..3 {
            g.iterate(&mut fresh).unwrap();
        }
        assert_eq!(g.gaps_and_evs().unwrap(), on);
        g.sync_to_cpu(&mut fresh).unwrap();
        assert_eq!(fresh.arena_snapshot(), kept.arena_snapshot());
    }

    #[test]
    fn samples_for_gap_ramps_in_stages() {
        assert_eq!(samples_for_gap(0.05), 32);
        assert_eq!(samples_for_gap(MIN_ABOVE_GAP), 32);
        assert_eq!(samples_for_gap(0.0149), 64);
        assert_eq!(samples_for_gap(STAGE_64_ABOVE_GAP), 64);
        assert_eq!(samples_for_gap(0.0059), 128);
        assert_eq!(samples_for_gap(STAGE_128_ABOVE_GAP), 128);
        assert_eq!(samples_for_gap(0.0029), 256);
        assert_eq!(samples_for_gap(STAGE_256_ABOVE_GAP), 256);
        assert_eq!(samples_for_gap(0.0014), 512);
        assert_eq!(samples_for_gap(STAGE_512_ABOVE_GAP), 512);
        assert_eq!(samples_for_gap(0.0007), SAMPLES as u32);
        assert_eq!(samples_for_gap(0.0), SAMPLES as u32);
    }

    /// Needs a card. Ramping 64 -> 256 -> 1,024 restores window 0 cleanly
    /// and matches a fresh engine started at 256 samples.
    #[test]
    fn ramped_samples_match_fresh_engine() {
        let mut kept = four_seats();
        let mut g = rotating(&kept);
        for _ in 0..4 {
            g.iterate(&mut kept).unwrap();
        }
        g.set_learning_samples(256).unwrap();
        assert_eq!(g.learning_samples(), 256);
        assert!(g.rotating());
        for _ in 0..3 {
            g.iterate(&mut kept).unwrap();
        }
        let mid = g.gaps_and_evs().unwrap();
        g.sync_to_cpu(&mut kept).unwrap();
        let mid_arena = kept.arena_snapshot();
        g.set_learning_samples(SAMPLES as u32).unwrap();
        assert_eq!(g.learning_samples(), SAMPLES as u32);
        assert!(!g.rotating());
        let full = g.gaps_and_evs().unwrap();
        drop(g);

        let mut fresh = four_seats();
        let mut g = rotating(&fresh);
        for _ in 0..4 {
            g.iterate(&mut fresh).unwrap();
        }
        g.sync_to_cpu(&mut fresh).unwrap();
        drop(g);
        let (mut g, _) = PreflopGpu::new_throughput(&fresh, 2000).unwrap();
        g.learn_on_samples(&fresh, 256, LEARN_SEED).unwrap();
        for _ in 0..3 {
            g.iterate(&mut fresh).unwrap();
        }
        assert_eq!(g.gaps_and_evs().unwrap(), mid);
        assert_eq!(g.gaps_and_evs().unwrap(), full);
        g.sync_to_cpu(&mut fresh).unwrap();
        assert_eq!(fresh.arena_snapshot(), mid_arena);
    }

    #[test]
    fn a_cycle_uses_every_deal_once() {
        for samples in [32usize, 64, 128, 256, 512] {
            let blocks = SAMPLES / samples;
            for seat in 0..8 {
                for cycle in 0..50 {
                    let mut seen = vec![0u32; SAMPLES];
                    for at in 0..blocks {
                        let round = (cycle * blocks + at) as u32;
                        let start = window_index(1, samples, round, seat) * WINDOW_STEP;
                        seen[start..start + samples]
                            .iter_mut()
                            .for_each(|n| *n += 1);
                    }
                    assert!(
                        seen.iter().all(|&n| n == 1),
                        "{samples} samples, seat {seat}"
                    );
                }
            }
        }
    }
}
