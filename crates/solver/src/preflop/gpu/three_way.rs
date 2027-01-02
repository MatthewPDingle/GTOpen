//! Pots of three on the GPU (three_way.cu): the short form of the exact 3-way
//! table (preflop/three_way.rs) on the device, and the list of the pots that
//! it prices, the only one of a terminal as well as side pots. The CPU
//! reference is `ThreeWay::shares`. A game of two players, or one that prices
//! these pots by sample deals, has no `ThreeWayGpu`: nothing is compiled,
//! allocated or launched.
use super::{
    super::three_way::{blocked::Blocked, ThreeWay, DIRECTIONS, PAIRS},
    *,
};

/// The node, the seats that can win the pot, and which of the side pots it is.
pub(super) type Job = [u32; NUMBERS];
const NUMBERS: usize = 3;
/// The terminal's only pot.
const ONLY_POT: u32 = u32::MAX;

pub(super) struct ThreeWayGpu {
    f_pots: CudaFunction,
    /// In tree order, the numbers of each one after the other.
    d_jobs: CudaSlice<u32>,
    d_others: CudaSlice<f32>,
    d_core: CudaSlice<f32>,
    d_hero: CudaSlice<f32>,
    d_told_apart: CudaSlice<f32>,
}

/// Every pot that exactly three seats can win, in tree order.
pub(super) fn jobs(s: &PreflopSolver, side_pots: &SidePots) -> Vec<Job> {
    let mut jobs: Vec<Job> = only_pots(s)
        .map(|node| [node, s.nodes[node as usize].live, ONLY_POT])
        .collect();
    if s.three_way.is_some() {
        for (at, &node) in side_pots.terms.iter().enumerate().take(side_pots.count) {
            for pot in side_pots.start[at]..side_pots.start[at + 1] {
                let seats = side_pots.mask[pot as usize] as u32;
                if seats.count_ones() == 3 {
                    jobs.push([node, seats, pot]);
                }
            }
        }
    }
    jobs.sort_unstable();
    jobs
}

/// The terminals whose only pot the table prices, in tree order.
fn only_pots(s: &PreflopSolver) -> impl Iterator<Item = u32> + '_ {
    let nodes = s.nodes.iter().enumerate();
    nodes
        .filter(|(_, nd)| exact_terminal(s, nd) && nd.side_pots.is_empty())
        .map(|(i, _)| i as u32)
}

/// Device bytes of the list and the numbers that so many pots take.
pub(super) fn bytes_of(jobs: usize) -> usize {
    match jobs {
        0 => 0,
        _ => {
            let short = (2 * NUM_CLASSES + PAIRS) * DIRECTIONS;
            jobs * size_of::<Job>() + (short + Blocked::NUMBERS) * size_of::<f32>()
        }
    }
}

/// The same for a built game, for the VRAM estimate.
pub(super) fn bytes(s: &PreflopSolver, side_pots: &SidePots) -> usize {
    bytes_of(jobs(s, side_pots).len())
}

impl ThreeWayGpu {
    /// Pots in the list.
    fn count(&self) -> usize {
        self.d_jobs.len() / NUMBERS
    }

    /// What it takes of the card's memory.
    pub(super) fn bytes(&self) -> usize {
        bytes_of(self.count())
    }

    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        side_pots: &SidePots,
        arch: &'static str,
    ) -> Result<Option<Self>, String> {
        let jobs = jobs(s, side_pots);
        if jobs.is_empty() {
            return Ok(None);
        }
        let ThreeWay { short, blocked } = ThreeWay::shared();
        let hero: Vec<f32> = short.hero().flatten().copied().collect();
        static PROGRAM: KeptModule = KeptModule::new();
        let module = PROGRAM.get(ctx, arch, include_str!("three_way.cu"))?;
        Ok(Some(Self {
            f_pots: module.load_function("pf_three_way").map_err(e)?,
            d_jobs: stream.clone_htod(jobs.as_flattened()).map_err(e)?,
            d_others: stream.clone_htod(short.others.as_flattened()).map_err(e)?,
            d_core: stream.clone_htod(short.core.as_flattened()).map_err(e)?,
            d_hero: stream.clone_htod(&hero).map_err(e)?,
            d_told_apart: stream.clone_htod(&blocked.numbers()).map_err(e)?,
        }))
    }
}

impl PreflopGpu {
    /// Price traverser `p`'s pots of three among the jobs `first..first +
    /// count` (all of them on the normal plan, one part's on the large-game
    /// plan). Runs after the other showdown kernels and before the three-player
    /// net's corrections and the blockers.
    pub(super) fn three_way_terminals_in(
        &mut self,
        p: i32,
        first: usize,
        count: usize,
    ) -> Result<(), String> {
        let Some(t) = self.three_way.as_ref().filter(|_| count > 0) else {
            return Ok(());
        };
        let jobs = t.d_jobs.slice(NUMBERS * first..NUMBERS * (first + count));
        let n = count as u32;
        unsafe {
            self.stream
                .launch_builder(&t.f_pots)
                .arg(&jobs)
                .arg(&n)
                .arg(&p)
                .arg(&self.np)
                .arg(&self.d_pots)
                .arg(&self.d_sp_amount)
                .arg(&self.d_inv)
                .arg(&t.d_others)
                .arg(&t.d_core)
                .arg(&t.d_hero)
                .arg(&t.d_told_apart)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(LaunchConfig {
                    grid_dim: (n, 1, 1),
                    // four threads for each of an opponent's numbers
                    block_dim: (4 * DIRECTIONS as u32, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// `three_way_terminals_in` for the whole tree.
    pub(super) fn three_way_terminals(&mut self, p: i32) -> Result<(), String> {
        let count = self.three_way.as_ref().map_or(0, |t| t.count());
        self.three_way_terminals_in(p, 0, count)
    }
}
