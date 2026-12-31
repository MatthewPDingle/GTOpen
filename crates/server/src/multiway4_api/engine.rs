//! Choose the engine before mutating the session. A GPU worker owns its
//! resident copy and releases it before giving up its CardUse. Between
//! rounds the session's ordinary Mw4Solver is always ready for Browse.

use super::{Algorithm, Arc, AtomicBool, Mw4Progress, Mw4Solver, Serialize};
use solver::multiway4::solver_gpu_bytes;

#[derive(Clone, Default, Serialize)]
pub(super) struct Info {
    pub gpu_available: bool,
    pub gpu_mb: f64,
    pub gpu_fits: bool,
    pub gpu: bool,
    pub gpu_note: String,
}

#[cfg(not(feature = "gpu"))]
const NO_CUDA: &str = "Four-player GPU solves need NVIDIA support in this copy of GTOpen.";

#[cfg(not(feature = "gpu"))]
fn budget() -> Result<u64, String> {
    Err(NO_CUDA.into())
}

#[cfg(not(feature = "gpu"))]
fn static_budget() -> Result<u64, String> {
    Err(NO_CUDA.into())
}

#[cfg(feature = "gpu")]
fn budget() -> Result<u64, String> {
    solver::multiway4::gpu::vram_budget_bytes()
}

#[cfg(feature = "gpu")]
fn static_budget() -> Result<u64, String> {
    solver::multiway4::gpu::vram_static_limit_bytes()
}

impl Info {
    pub fn estimate(bytes: u64) -> Self {
        let room = budget();
        #[cfg(feature = "gpu")]
        // Get the card program ready while the user is still in Setup, but
        // only for a four-player spot: every page asks for the idle status.
        if bytes > 0 && room.as_ref().is_ok_and(|&cap| cap > 0 && bytes <= cap) {
            solver::multiway4::gpu::warm_up();
        }
        Self {
            gpu_mb: bytes as f64 / 1e6,
            gpu_available: room.is_ok(),
            gpu_fits: room.is_ok_and(|cap| bytes <= cap),
            ..Default::default()
        }
    }

    pub fn of(s: &Mw4Solver, algo: Algorithm) -> Self {
        Self::estimate(solver_gpu_bytes(s, algo))
    }
}

pub(super) enum Engine {
    Cpu,
    #[cfg(feature = "gpu")]
    Cuda {
        solver: Box<solver::multiway4::gpu::Mw4GpuSolver>,
        _card: crate::card::CardUse<'static>,
    },
}

/// Whether the card finishes a solve before the processor, with the upload,
/// a copy back after each round and the accuracy checks on the clock. Timings:
/// docs/four-way-gpu.md. `entries` counts every action, hand and runout.
fn worth_upload(
    street: u8,
    mut hands: [usize; 4],
    entries: u64,
    prizes: bool,
    rounds: u32,
    workers: usize,
) -> bool {
    // The second smallest range, so that one wide seat does not count as
    // four, and one tight seat does not hide three broad ranges.
    hands.sort_unstable();
    let width = hands[1];
    if street == 2 {
        // The processor shares a river's bets among its cores, and a round
        // for chips takes it a few milliseconds. Prizes cost more per deal.
        return prizes && width >= 40 && entries >= 2_560;
    }
    // Even an all-in turn with six hands per seat has 18,816 entries
    // across its river cards. It already amortizes both transfers.
    let workers = workers.clamp(4, 48) as u64;
    let floor = if rounds <= 2 { 384 } else { 256 };
    width >= 4 && entries >= workers * floor
}

fn prefer_cpu(solver: &Mw4Solver, rounds: u32) -> Option<&'static str> {
    let spot = solver.spot();
    let tree = spot.tree();
    if !worth_upload(
        tree.nodes[0].street,
        spot.hands().each_ref().map(Vec::len),
        tree.entries,
        spot.config().tree.icm.is_some(),
        rounds,
        rayon::current_num_threads(),
    ) {
        return Some("Using the CPU, which is faster for this spot.");
    }
    #[cfg(feature = "gpu")]
    {
        let large_tree = tree.nodes[0].street < 2 && tree.entries >= 200_000;
        solver::multiway4::gpu::auto_cpu_reason(large_tree)
    }
    #[cfg(not(feature = "gpu"))]
    {
        None
    }
}

impl Engine {
    pub fn is_gpu(&self) -> bool {
        !matches!(self, Self::Cpu)
    }

    /// Check an explicit GPU request against static availability and memory
    /// limits before standing down background work. Live free GPU memory is
    /// still checked in `prepare` after `share::make_way` and `card::take`.
    pub fn preflight(
        name: &str,
        solver: &Mw4Solver,
        algo: Algorithm,
        cap: u64,
    ) -> Result<(), String> {
        if name != "gpu" {
            return Ok(());
        }
        let bytes = solver_gpu_bytes(solver, algo);
        let room = static_budget().map_err(|why| format!("Cannot solve on the GPU. {why}"))?;
        let limit = room.min(cap);
        if bytes > limit {
            let size = |b: u64| {
                if bytes - limit < 1_000 {
                    format!("{b} bytes")
                } else {
                    format!("{:.3} MB", b as f64 / 1e6)
                }
            };
            return Err(format!(
                "Cannot solve on the GPU. Four players need {} of GPU memory. The GPU memory limit allows {}.",
                size(bytes),
                size(limit)
            ));
        }
        Ok(())
    }

    pub fn prepare(
        name: &str,
        solver: &Mw4Solver,
        algo: Algorithm,
        rounds: u32,
        stop: &Arc<AtomicBool>,
        cap: u64,
    ) -> Result<(Self, Info), String> {
        let bytes = solver_gpu_bytes(solver, algo);
        let mut info = Info::estimate(bytes);
        info.gpu_fits &= bytes <= cap;
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("GPU start was stopped".into());
        }
        if name == "cpu" || (name == "auto" && !info.gpu_available) {
            return Ok((Self::Cpu, info));
        }
        if name == "auto" {
            if !info.gpu_fits {
                info.gpu_note = "Using the CPU. The tree exceeds the GPU memory limit.".into();
                return Ok((Self::Cpu, info));
            }
            if let Some(why) = prefer_cpu(solver, rounds) {
                info.gpu_note = why.into();
                return Ok((Self::Cpu, info));
            }
        }
        let gpu = Self::upload(solver, algo, stop, cap);
        match gpu {
            Ok(engine) => {
                info.gpu = true;
                info.gpu_fits = true;
                Ok((engine, info))
            }
            Err(why) if stop.load(std::sync::atomic::Ordering::Acquire) => Err(why),
            Err(why) if name == "gpu" => Err(format!("Cannot solve on the GPU. {why}")),
            Err(why) => {
                info.gpu_note = format!("Using the CPU. {why}");
                Ok((Self::Cpu, info))
            }
        }
    }

    #[cfg(not(feature = "gpu"))]
    fn upload(_: &Mw4Solver, _: Algorithm, _: &Arc<AtomicBool>, _: u64) -> Result<Self, String> {
        Err(NO_CUDA.into())
    }

    #[cfg(feature = "gpu")]
    fn upload(
        s: &Mw4Solver,
        algo: Algorithm,
        stop: &Arc<AtomicBool>,
        cap: u64,
    ) -> Result<Self, String> {
        let card = crate::card::take(stop, || {});
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("GPU start was stopped".into());
        }
        let solver = solver::multiway4::gpu::Mw4GpuSolver::with_budget(s, algo, cap)?;
        Ok(Self::Cuda {
            solver: Box::new(solver),
            _card: card,
        })
    }

    pub fn iterate(
        &mut self,
        cpu: &mut Mw4Solver,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        match self {
            Self::Cpu => Ok(cpu.iterate_until(quit)),
            #[cfg(feature = "gpu")]
            Self::Cuda { solver, .. } => {
                let whole = solver.iterate_until(quit)?;
                solver.sync_to_cpu(cpu)?;
                Ok(whole)
            }
        }
    }

    pub fn progress(
        &mut self,
        cpu: &Mw4Solver,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Mw4Progress>, String> {
        match self {
            Self::Cpu => Ok(cpu.progress_until(quit)),
            #[cfg(feature = "gpu")]
            Self::Cuda { solver, .. } => solver.progress_until(quit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solver::{
        multiway4::{Mw4Spot, Mw4SpotConfig, Mw4TreeConfig},
        Storage,
    };

    #[test]
    fn auto_takes_the_card_where_it_is_faster() {
        for workers in [4, 16, 64] {
            for (street, width, entries, prizes) in [
                (2, 50, 3_200, true),
                (2, 100, 6_400, true),
                (1, 6, 18_816, false),
                (1, 6, 18_816, true),
                (1, 150, 5_078_400, false),
                (1, 250, 8_464_000, false),
                (1, 50, 310_400, true),
                (0, 20, 3_074_560, false),
            ] {
                assert!(worth_upload(
                    street, [width; 4], entries, prizes, 10, workers
                ));
            }
            // Rivers for chips, narrow to wide, and a narrow one for prizes.
            assert!(!worth_upload(2, [24; 4], 8_160, false, 10, workers));
            assert!(!worth_upload(2, [100; 4], 34_000, false, 10, workers));
            assert!(!worth_upload(2, [250; 4], 85_000, false, 10, workers));
            assert!(!worth_upload(2, [16; 4], 1_024, true, 10, workers));
            assert!(!worth_upload(2, [4, 6, 8, 600], 34_000, true, 10, workers));
        }
        assert!(worth_upload(1, [8; 4], 6_000, false, 10, 4));
        assert!(!worth_upload(1, [8; 4], 6_000, false, 10, 32));
        assert!(!worth_upload(1, [1, 2, 150, 600], 90_000, true, 10, 32));
    }

    #[test]
    fn stop_during_auto_prepare_errors_instead_of_cpu_fallback() {
        let spot = Arc::new(
            Mw4Spot::new(Mw4SpotConfig {
                board: "Ks9d4c2h8d".into(),
                dead: String::new(),
                ranges: ["AA", "KK", "QQ", "JJ"].map(String::from),
                tree: Mw4TreeConfig::uniform(20., 40., &[], &[]),
            })
            .unwrap(),
        );
        let solver = Mw4Solver::new(spot, Storage::F32);
        let stop = Arc::new(AtomicBool::new(true));
        let err = match Engine::prepare("auto", &solver, Algorithm::Dcfr, 10, &stop, u64::MAX) {
            Ok(_) => panic!("stopped auto prepare must not fall back to CPU"),
            Err(why) => why,
        };
        assert!(err.contains("stopped"), "unexpected error: {err}");
    }
}
