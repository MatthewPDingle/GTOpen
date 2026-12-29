//! Leaving a long traversal before its end, with three and four players.

use std::sync::atomic::{AtomicBool, Ordering};

/// Lets a long traversal be left before its end. Asked before every card
/// that is dealt: a river has none and always runs to its end.
pub(crate) struct Exit<'a> {
    quit: &'a (dyn Fn() -> bool + Sync),
    /// Some branch was skipped, so what its ancestors add up is not whole.
    left: AtomicBool,
}

impl<'a> Exit<'a> {
    pub(crate) fn when(quit: &'a (dyn Fn() -> bool + Sync)) -> Self {
        Self {
            quit,
            left: AtomicBool::new(false),
        }
    }

    pub(crate) fn left(&self) -> bool {
        self.left.load(Ordering::Relaxed)
    }

    pub(crate) fn now(&self) -> bool {
        if !self.left() && (self.quit)() {
            self.left.store(true, Ordering::Relaxed);
        }
        self.left()
    }
}
