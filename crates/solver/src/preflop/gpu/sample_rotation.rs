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
//! valid. The window is a function of the seed, the round and the seat, so a
//! solve gives the same digits whether it runs in one go or is stopped and
//! picked up by a new engine. They are not the digits of a full-sample solve.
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
pub const ROTATE_ABOVE_GAP: f64 = 0.01;

pub(super) struct Rotation {
    samples: u32,
    seed: u64,
    /// One entry per window start (entry i starts at sample i * batch).
    tables: Vec<Tables>,
    /// The entry on the device now; 0 is the original order.
    current: usize,
    /// Off: learning passes use every sample until it is switched on again.
    on: bool,
}

impl Rotation {
    /// The window of seat `seat`'s update in round `round` (SplitMix64 of the three).
    fn window(&self, round: u32, seat: i32) -> usize {
        let mut z = self
            .seed
            .wrapping_add(
                ((round as u64) << 8 | (seat as u64 & 0xff)).wrapping_mul(0x9e3779b97f4a7c15),
            )
            .wrapping_add(0x9e3779b97f4a7c15);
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
            seed,
            tables,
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
        self.stream.synchronize().map_err(e)?;
        if let Some(r) = self.rotation.as_mut() {
            r.on = on;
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

    /// Before a seat's learning pass (`Some((round, seat))`): its window.
    /// Otherwise: all samples in their original order, as every check expects.
    pub(super) fn rotate_samples(&mut self, learning: Option<(u32, i32)>) -> Result<(), String> {
        let Some(r) = self.rotation.as_mut() else {
            return Ok(());
        };
        let learning = learning.filter(|_| r.on);
        let index = learning.map_or(0, |(round, seat)| r.window(round, seat));
        self.mw_samples = if learning.is_some() {
            r.samples
        } else {
            SAMPLES as u32
        };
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

    fn rotating(s: &PreflopSolver) -> PreflopGpu {
        let (mut g, _) = PreflopGpu::new_throughput(s, 2000).unwrap();
        g.learn_on_samples(s, 64, LEARN_SEED).unwrap();
        assert_eq!(g.learning_samples(), 64);
        g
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
    fn every_window_start_is_drawn() {
        let r = Rotation {
            samples: 64,
            seed: 1,
            tables: (0..32)
                .map(|_| Tables {
                    order: vec![],
                    lower: vec![],
                    upper: vec![],
                    packed: None,
                })
                .collect(),
            current: 0,
            on: true,
        };
        let mut seen = [0u32; 32];
        for round in 0..534 {
            for seat in 0..6 {
                seen[r.window(round, seat)] += 1;
            }
        }
        assert!(seen.iter().all(|&n| n > 50 && n < 150), "{seen:?}");
        // a seat must not be tied to a few windows, nor a round to one
        for seat in 0..6 {
            let mut own = [false; 32];
            (0..534).for_each(|round| own[r.window(round, seat)] = true);
            assert!(own.iter().all(|&x| x));
        }
        assert!((0..6).any(|seat| r.window(9, seat) != r.window(9, 0)));
        assert_eq!(r.window(40, 3), r.window(40, 3));
    }
}
