//! Three-player postflop solving: tree, spot, exact terminal evaluation and
//! CFR. Independent of the heads-up engine so heads-up saves, kernels and
//! results are untouched.

pub mod deal;
#[cfg(test)]
mod deal_tests;
pub mod eval;
pub mod game;
#[cfg(feature = "card")]
pub mod gpu;
pub mod icm;
pub mod locks;
mod pairs;
pub mod played;
pub mod profile;
pub mod query;
pub mod reasons;
#[cfg(test)]
mod reasons_tests;
mod report;
#[cfg(test)]
mod report_tests;
pub mod resize;
pub mod save;
#[cfg(test)]
mod seat_size_tests;
pub mod solver;
#[cfg(test)]
mod tests;
pub mod tree;
mod without_locks;

pub use game::{MwSize, MwSpot, MwSpotConfig};
pub use solver::{MwProgress, MwSolver};
pub use tree::{MwTreeConfig, NP};
