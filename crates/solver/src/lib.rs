//! GTO postflop solver core: game tree construction, discounted CFR,
//! exploitability measurement and strategy inspection.

/// Hot paths use pooled scratch buffers (see `scratch`), but tree building
/// and queries still allocate from many threads; mimalloc removes the
/// resulting allocator contention.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(all(feature = "preflop-research", feature = "rocm"))]
compile_error!("the research engines are written for CUDA only: build them without `rocm`");

pub mod best_response;
pub mod cards;
pub mod cfr;
pub mod check_plan;
#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
pub mod clusters;
mod contextual_postflop;
pub mod datagen;
pub mod datagen3;
pub mod datagen_mix;
pub mod datagen_turn;
pub mod deal;
#[cfg(feature = "card")]
pub mod device;
pub mod evaluator;
mod exit;
pub mod files;
#[cfg(feature = "card")]
pub mod first_pass;
pub mod fit;
pub mod game;
#[cfg(feature = "card")]
pub mod gpu;
pub mod gpu_turn;
#[cfg(all(test, not(feature = "card")))]
#[path = "gpu/wddm.rs"]
mod gpu_wddm_tests;
pub mod hand_runouts;
#[cfg(feature = "rocm")]
pub mod hip;
pub mod icm;
pub mod lock_history;
#[cfg(all(feature = "metal", target_os = "macos"))]
pub mod metal;
pub mod multiway;
pub mod multiway4;
mod pack;
pub mod preflop;
pub mod query;
pub mod range;
pub mod reasons;
pub mod report;
pub mod resize;
mod river;
pub mod rnr;
pub mod save;
pub mod scratch;
pub mod seven_deuce;
pub mod share;
pub mod side_game;
pub mod size_sweep;
pub mod store;
pub mod subgame;
pub mod sysmem;
pub mod tree;
pub mod upi;
mod values;
pub mod warm;
pub mod without_locks;

pub use cards::*;
pub use cfr::{Algorithm, Progress, RunOptions, Solver};
pub use game::{Spot, SpotConfig};
pub use lock_history::{LockHistoryView, LockView, LocksView};
pub use query::{LockMode, NodeView, PathStep};
pub use range::Range;
pub use store::Storage;
pub use tree::{parse_sizes, BetSize, StreetSizing, TreeConfig};
