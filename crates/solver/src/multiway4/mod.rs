//! Exact four-player postflop games. Seats are in postflop action order.
//! All four hole-card distributions survive a fold, even in a heads-up pot.
//! Only the betting topology is shared across runouts. Each ordered public
//! history has its own strategies, regrets and (for PCFR+) predictions.
//!
//! ```
//! use solver::{multiway4::*, parse_sizes, RunOptions, Storage};
//! use std::sync::{Arc, atomic::AtomicBool};
//! # fn main() -> Result<(), String> {
//! let mut tree = Mw4TreeConfig::uniform(20.0, 32.0, &parse_sizes("50")?, &[]);
//! tree.stacks = [12.0, 18.0, 32.0, 32.0];
//! let cfg = Mw4SpotConfig::new("Ks9d4c2h8d",
//!     ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"], tree);
//! let spot = Arc::new(Mw4Spot::new_with_limit(cfg, Some(50_000))?);
//! let mut solver = Mw4Solver::new(spot, Storage::F32);
//! let opts = RunOptions { max_iterations: 5, check_every: 5, target_exploit_pct: 0.49 };
//! let progress = solver.run(&opts, &AtomicBool::new(false), |_| {});
//! assert!(progress.exploit_pct_pot.is_finite());
//! assert_eq!(solver.node_view(&[])?.player, Some(0));
//! # Ok(())
//! # }
//! ```

pub mod eval;
pub mod game;
#[cfg(feature = "card")]
pub mod gpu;
mod layout;
mod ordered;
mod pairs;
mod payoff;
mod query;
mod save;
mod solver;
#[cfg(test)]
mod tests;
pub mod tree;
mod without_locks;

pub use game::{Mw4Spot, Mw4SpotConfig};
pub use layout::{gpu_bytes, solver_gpu_bytes};
pub use query::Mw4NodeView;
pub use solver::{Mw4Progress, Mw4Solver};
pub use tree::{Mw4TreeConfig, NP};
