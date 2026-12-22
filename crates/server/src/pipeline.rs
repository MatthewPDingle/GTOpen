//! A batch of solves (a report's flops, My Hands' flops) with its steps
//! overlapped.
//!
//! A flop goes through three steps: its tree and arenas are set up, it is
//! solved, and the answer is read out and written down. Only the middle one
//! uses the graphics card, so taking the flops one after the other leaves
//! the card waiting through the other two. `run` sets up the next flop and
//! reads out the last one while the card solves the one between.
//!
//! What each flop is solved from and to does not depend on its neighbours,
//! so the answers are the same to the last digit either way. Two things
//! keep it so:
//! - `Room`: the flops held at once fit the memory cap one flop was judged
//!   against. A flop that finds no room waits; it is never solved in a
//!   smaller format because a neighbour is still in memory.
//! - `Card`: how much the card can take is measured while none of the
//!   batch's own solves is on it, and a solve that has to wait for the card
//!   waits, instead of finding it full and going to the processor.

use std::any::Any;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::mpsc::sync_channel;
use std::sync::Condvar;

use super::*;

/// Memory (MB) shared by the solves of a batch.
#[derive(Default)]
pub(crate) struct Room {
    held: Mutex<f64>,
    freed: Condvar,
}

/// A part of a `Room`, given back when dropped.
pub(crate) struct Claim<'a> {
    room: &'a Room,
    mb: f64,
}

impl Room {
    /// Wait until `mb` more fit under `cap_mb`, or nothing else is held: a
    /// solve that is alone is judged by its own checks, not by this one.
    pub(crate) fn claim(&self, mb: f64, cap_mb: f64) -> Claim<'_> {
        let mut held = lock_unpoisoned(&self.held);
        while *held > 0.0 && *held + mb > cap_mb {
            held = self.freed.wait(held).unwrap_or_else(|p| p.into_inner());
        }
        // at least a little, so that `held > 0` says somebody is in
        let mb = mb.max(1e-3);
        *held += mb;
        Claim { room: self, mb }
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut held = lock_unpoisoned(&self.room.held);
        *held -= self.mb;
        if *held < 1e-4 {
            *held = 0.0; // no rounding left over: the room is empty
        }
        drop(held);
        self.room.freed.notify_all();
    }
}

/// The graphics card as a batch sees it: one of its solves at a time, and
/// how much one may use.
pub(crate) struct Card {
    room: Room,
    budget_mb: Mutex<Option<f64>>,
}

impl Card {
    pub(crate) fn new() -> Card {
        Card {
            room: Room::default(),
            budget_mb: Mutex::new(batch_card_mb()),
        }
    }

    /// The card's budget (MB) when none of the batch's solves was on it;
    /// `None` when no card is usable.
    pub(crate) fn budget_mb(&self) -> Option<f64> {
        *lock_unpoisoned(&self.budget_mb)
    }

    /// Run a solve that may use the card, alone on it.
    pub(crate) fn alone<T>(&self, solve: impl FnOnce() -> T) -> T {
        let turn = self.room.claim(0.0, 0.0);
        let out = solve();
        // the solve's memory is free again: what the next one will find
        let now = batch_card_mb();
        *lock_unpoisoned(&self.budget_mb) = now;
        drop(turn);
        out
    }
}

/// What travels between the steps: a step's result, or the panic it ended
/// with, which `run` raises again on the caller's thread.
type Passed<T, E> = Result<Result<T, E>, Box<dyn Any + Send>>;

/// Take items `0..n` through `prepare`, `solve` and `read`, and hand every
/// result to `done` in order, on the caller's thread. An item that fails a
/// step skips the rest. `done` returns whether to go on: after `false`
/// nothing new starts, and a solve in progress ends at its own stop flag.
///
/// `overlap`: up to one item in each step at a time, `prepare` and `solve`
/// on threads of their own. Without it, one item after the other.
pub(crate) fn run<P, S, R, E>(
    n: usize,
    overlap: bool,
    prepare: impl Fn(usize) -> Result<P, E> + Sync,
    solve: impl Fn(usize, P) -> Result<S, E> + Sync,
    read: impl Fn(usize, S) -> Result<R, E>,
    mut done: impl FnMut(usize, Result<R, E>) -> bool,
) where
    P: Send,
    S: Send,
    E: Send,
{
    if !overlap || n < 2 {
        for i in 0..n {
            let out = prepare(i)
                .and_then(|p| solve(i, p))
                .and_then(|s| read(i, s));
            if !done(i, out) {
                return;
            }
        }
        return;
    }
    let mut crash = None;
    std::thread::scope(|scope| {
        // a prepared item is handed over, not queued: with one more waiting
        // for `read`, at most four are in memory (and `Room` may allow fewer)
        let (to_solve, prepared) = sync_channel::<Passed<P, E>>(0);
        let (to_read, solved) = sync_channel::<Passed<S, E>>(1);
        let (prepare, solve) = (&prepare, &solve);
        scope.spawn(move || {
            for i in 0..n {
                let out = catch_unwind(AssertUnwindSafe(|| prepare(i)));
                let crashed = out.is_err();
                // nobody takes it: the batch has ended
                if to_solve.send(out).is_err() || crashed {
                    return;
                }
            }
        });
        scope.spawn(move || {
            for (i, item) in prepared.iter().enumerate() {
                let out = match item {
                    Ok(Ok(p)) => catch_unwind(AssertUnwindSafe(|| solve(i, p))),
                    Ok(Err(e)) => Ok(Err(e)),
                    Err(crash) => Err(crash),
                };
                let crashed = out.is_err();
                if to_read.send(out).is_err() || crashed {
                    return;
                }
            }
        });
        // owned here, so that leaving the loop lets the other threads end
        for (i, item) in solved.into_iter().enumerate() {
            match item {
                Ok(out) => {
                    if !done(i, out.and_then(|s| read(i, s))) {
                        return;
                    }
                }
                Err(payload) => {
                    crash = Some(payload);
                    return;
                }
            }
        }
    });
    if let Some(payload) = crash {
        resume_unwind(payload);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use super::*;

    /// Items through `run`, each step noting what it does; what `done` heard.
    fn heard(n: usize, overlap: bool, fails: &[(usize, char)], last: usize) -> Vec<String> {
        let fail = |i: usize, step: char| {
            if fails.contains(&(i, step)) {
                Err(format!("{step} failed"))
            } else {
                Ok(i * 10)
            }
        };
        let mut out = Vec::new();
        run(
            n,
            overlap,
            |i| fail(i, 'p'),
            |i, x| fail(i, 's').map(|_| x + 1),
            |i, x| fail(i, 'r').map(|_| x + 1),
            |i, r| {
                out.push(format!("{i}: {r:?}"));
                i < last
            },
        );
        out
    }

    #[test]
    fn overlapped_items_arrive_in_order_like_the_others() {
        for n in [0, 1, 2, 7] {
            assert_eq!(heard(n, true, &[], 99), heard(n, false, &[], 99));
        }
        let fails = [(1, 'p'), (2, 's'), (4, 'r')];
        let all = heard(6, true, &fails, 99);
        assert_eq!(all, heard(6, false, &fails, 99));
        assert_eq!(all[1], "1: Err(\"p failed\")");
        assert_eq!(all[5], "5: Ok(52)");
        // `done` said stop after item 2: nothing after it is heard
        assert_eq!(heard(6, true, &[], 2).len(), 3);
    }

    #[test]
    fn the_steps_overlap_but_a_step_takes_one_item_at_a_time() {
        let most = |x: &AtomicUsize, now: &AtomicUsize| {
            x.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(5));
            now.fetch_sub(1, Ordering::SeqCst);
        };
        let zero = || AtomicUsize::new(0);
        let (solving, solves, busy, steps) = (zero(), zero(), zero(), zero());
        run(
            8,
            true,
            |_| -> Result<(), ()> {
                most(&steps, &busy);
                Ok(())
            },
            |_, _| {
                busy.fetch_add(1, Ordering::SeqCst);
                most(&solves, &solving);
                busy.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            |_, _| {
                most(&steps, &busy);
                Ok(())
            },
            |_, _| true,
        );
        assert_eq!(solves.load(Ordering::SeqCst), 1);
        assert!(steps.load(Ordering::SeqCst) > 1, "nothing overlapped");
    }

    #[test]
    fn a_panic_in_any_step_reaches_the_caller() {
        for step in ['p', 's', 'r'] {
            for overlap in [false, true] {
                let boom = |i: usize, here: char| {
                    assert!(!(i == 2 && here == step), "boom in {here}");
                    Ok::<(), ()>(())
                };
                let mut seen = 0;
                let out = catch_unwind(AssertUnwindSafe(|| {
                    run(
                        5,
                        overlap,
                        |i| boom(i, 'p'),
                        |i, _| boom(i, 's'),
                        |i, _| boom(i, 'r'),
                        |_, _| {
                            seen += 1;
                            true
                        },
                    )
                }));
                let payload = out.expect_err("the panic was swallowed");
                assert_eq!(panic_msg(payload.as_ref()), format!("boom in {step}"));
                assert_eq!(seen, 2, "the items before it were finished");
            }
        }
    }

    #[test]
    fn a_room_holds_no_more_than_its_cap_and_one_that_is_too_big_goes_alone() {
        let room = Room::default();
        let (held, most) = (Mutex::new(0.0f64), Mutex::new(0.0f64));
        let sizes = [40.0, 30.0, 50.0, 250.0, 60.0, 0.0, 40.0, 90.0];
        std::thread::scope(|scope| {
            for mb in sizes {
                let (room, held, most) = (&room, &held, &most);
                scope.spawn(move || {
                    let claim = room.claim(mb, 100.0);
                    {
                        let mut h = held.lock().unwrap();
                        *h += mb;
                        let alone = mb > 100.0;
                        assert!(if alone { *h == mb } else { *h <= 100.0 }, "{h}");
                        let mut m = most.lock().unwrap();
                        *m = m.max(*h);
                    }
                    std::thread::sleep(Duration::from_millis(3));
                    *held.lock().unwrap() -= mb;
                    drop(claim);
                });
            }
        });
        assert_eq!(*most.lock().unwrap(), 250.0);
        assert_eq!(*lock_unpoisoned(&room.held), 0.0);
    }

    fn spot() -> SpotRequest {
        serde_json::from_value(serde_json::json!({
            "board": "Ks7h2d", "range_oop": "QQ,JJ,99,77,AhKh,AsKs,KQs,87s",
            "range_ip": "AA,TT,AQs,KJs,JTs,T9s,98s,22", "starting_pot": 10.0,
            "effective_stack": 40.0,
            "oop": [{"bet": "50", "raise": "60", "donk": ""}, {"bet": "50", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}],
            "ip": [{"bet": "50", "raise": "60", "donk": ""}, {"bet": "50", "raise": "60", "donk": ""}, {"bet": "75", "raise": "60", "donk": ""}],
        }))
        .unwrap()
    }

    /// The same boards one after the other and overlapped: the rows and the
    /// line files must match to the last character, but for the times.
    #[test]
    fn an_overlapped_report_has_the_answers_of_a_plain_one() {
        let boards = ["Ks7h2d5c", "9h8h6d2s", "7c7dAhTs", "Td9d4s3h3c", "QcJc2h2c"];
        let stop = AtomicBool::new(false);
        let spot = spot();
        let mut all = Vec::new();
        for overlap in [false, true] {
            let dir = std::env::temp_dir()
                .join(format!("gtopen-pipeline-{}-{overlap}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let (room, card) = (Room::default(), Card::new());
            let job = BoardJob {
                stop: &stop,
                spot: &spot,
                villain: None,
                max_iterations: 200,
                target: 0.3,
                storage: StoragePolicy::Auto,
                cap_mb: 4000.0,
                lines_dir: Some(&dir),
                why: true,
                share: None,
                batch: overlap.then_some((&room, &card)),
            };
            let mut rows = Vec::new();
            run(
                boards.len(),
                overlap,
                |i| board_set_up(&job, boards[i], None),
                |_, ready| card.alone(|| board_play(&job, ready, None)),
                |i, played| board_read(&job, boards[i], played, None),
                |i, solved| {
                    let Ok(b) = solved else {
                        panic!("{} was not solved", boards[i])
                    };
                    let mut row = b.row(boards[i], 1);
                    for time in ["seconds", "lines_seconds", "why_seconds"] {
                        row.as_object_mut().unwrap().remove(time);
                    }
                    let lines = std::fs::read_to_string(dir.join(format!("{}.json", boards[i])));
                    rows.push((row.to_string(), lines.unwrap()));
                    true
                },
            );
            std::fs::remove_dir_all(&dir).unwrap();
            assert_eq!(rows.len(), boards.len());
            all.push(rows);
        }
        assert!(all[0] == all[1], "the answers differ");
    }
}
