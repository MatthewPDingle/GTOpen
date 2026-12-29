//! Which solves use the graphics card, and waiting for one that is giving it
//! back.
//!
//! A solve keeps its graphics memory until it has ended, and STOP lets it end
//! with a last accuracy check and a copy of its strategies. A solve started in
//! those seconds would find the card full and go to the processor for good
//! (#326), so it waits for the stopped one. One that simply runs is not waited
//! for: with room for both, they share the card.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::Duration,
};

use crate::lock_unpoisoned;

/// Solves using the card, by their STOP flags.
#[derive(Default)]
struct Users(Mutex<Vec<Arc<AtomicBool>>>);

static CARD: LazyLock<Users> = LazyLock::new(Users::default);

/// A solve's use of the card, until dropped. Make it before the solver that
/// takes the memory, so that it is dropped after.
pub(crate) struct CardUse<'a> {
    users: &'a Users,
    stop: Arc<AtomicBool>,
}

/// Start using the card for the solve that `stop` stops, once no stopped
/// solve holds it any more. `waits` is called first if it has to wait; its
/// own STOP ends the waiting.
pub(crate) fn take(stop: &Arc<AtomicBool>, waits: impl FnOnce()) -> CardUse<'static> {
    CARD.take(stop, waits)
}

/// Whether a solve uses the card now.
pub(crate) fn in_use() -> bool {
    CARD.in_use()
}

impl Users {
    fn in_use(&self) -> bool {
        !lock_unpoisoned(&self.0).is_empty()
    }

    fn take(&self, stop: &Arc<AtomicBool>, waits: impl FnOnce()) -> CardUse<'_> {
        let mut waits = Some(waits);
        loop {
            {
                let mut users = lock_unpoisoned(&self.0);
                let leaving = users.iter().any(|user| user.load(Ordering::Relaxed));
                if !leaving || stop.load(Ordering::Relaxed) {
                    users.push(stop.clone());
                    return CardUse {
                        users: self,
                        stop: stop.clone(),
                    };
                }
            }
            if let Some(waits) = waits.take() {
                waits();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for CardUse<'_> {
    fn drop(&mut self) {
        let mut users = lock_unpoisoned(&self.users.0);
        if let Some(i) = users.iter().position(|user| Arc::ptr_eq(user, &self.stop)) {
            users.swap_remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_card_is_in_use_until_the_last_solve_has_ended() {
        let card = Users::default();
        let [one, two] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
        assert!(!card.in_use());
        let (first, second) = (card.take(&one, || ()), card.take(&two, || ()));
        drop(first);
        assert!(card.in_use());
        drop(second);
        assert!(!card.in_use());
    }

    #[test]
    fn a_solve_waits_for_a_stopped_one_only() {
        let card = Users::default();
        let [running, next] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
        let first = card.take(&running, || panic!("the card is free"));
        drop(card.take(&next, || panic!("a running solve shares the card")));

        // stopped, and still busy with its last check
        running.store(true, Ordering::Relaxed);
        let (told, waits) = mpsc::channel();
        let (has_it, got_it) = mpsc::channel();
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let _card = card.take(&next, || told.send(()).unwrap());
                has_it.send(()).unwrap();
            });
            waits.recv().unwrap();
            assert!(got_it.recv_timeout(Duration::from_millis(100)).is_err());
            drop(first);
            got_it.recv_timeout(Duration::from_secs(10)).unwrap();
        });

        // STOP on the solve that waits ends its wait
        let _first = card.take(&running, || ());
        std::thread::scope(|threads| {
            threads.spawn(|| drop(card.take(&next, || told.send(()).unwrap())));
            waits.recv().unwrap();
            next.store(true, Ordering::Relaxed);
        });
    }
}
