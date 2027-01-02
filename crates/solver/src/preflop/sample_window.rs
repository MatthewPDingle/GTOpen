//! Which of the 1,024 sample deals a learning round reads, where a graphics card
//! or a Mac's GPU plays it. How many, `sample_steps.rs` says.
use super::multiway::SAMPLES;

/// The app's seed: results must not depend on the day or the machine.
pub const LEARN_SEED: u64 = 90211;

/// Windows start at every `WINDOW_STEP`th sample, whatever the batch: a solve
/// rotates over the same deals in every plan and on every engine.
pub(crate) const WINDOW_STEP: usize = 32;

/// A share has to go into all samples a whole number of times, so that a cycle
/// of windows reads each of them once.
pub(crate) fn share(samples: u32) -> Result<usize, String> {
    let n = samples as usize;
    if !(WINDOW_STEP..SAMPLES).contains(&n) || !n.is_power_of_two() {
        return Err(format!(
            "a share of the samples is {WINDOW_STEP} or twice, four times ... as many, not {samples}"
        ));
    }
    Ok(n)
}

/// The window of `samples` deals for a seat's update, as a multiple of
/// `WINDOW_STEP`. A seat walks disjoint blocks that cover all 1,024 deals once
/// per cycle of `SAMPLES / samples` rounds, in an order shuffled for every
/// cycle, so no deal waits while others repeat.
pub(crate) fn window_index(seed: u64, samples: usize, round: u32, seat: i32) -> usize {
    let blocks = SAMPLES / samples;
    let (cycle, at) = (round as usize / blocks, round as usize % blocks);
    let mut z = seed
        .wrapping_add(((cycle as u64) << 8 | (seat as u64 & 0xff)).wrapping_mul(0x9e3779b97f4a7c15))
        .wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^= z >> 31;
    // `blocks` is a power of two, so an odd stride visits each block once.
    let first = z as usize % blocks;
    let stride = (z >> 32) as usize | 1;
    let block = (first + stride.wrapping_mul(at)) % blocks;
    block * (samples / WINDOW_STEP)
}

#[cfg(test)]
mod tests {
    use super::*;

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
