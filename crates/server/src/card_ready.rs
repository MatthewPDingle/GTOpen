//! The graphics card's programs made ready after a start, by a second run of
//! this program.
//!
//! NVIDIA's compiler and driver turn our programs into the card's own code the
//! first time each is needed, and keep that on disk. After an update the first
//! solves waited for it: a Preflop Lab game 15 s on a T4, a river 1.5 s. The
//! second run has everything made while the user still sets up the spot. At
//! every other start it finds it all there and ends after a moment.
//!
//! It is a program of its own because of what came of doing this in the server
//! (PR 677). The driver let a solve started meanwhile wait for its other work
//! (an installed GTOpen's river 2.6 s instead of 0.6), a program that could not
//! be made stayed missing until a restart, and a crash of the driver would have
//! taken GTOpen with it.

use std::{
    process::{Child, Command, Stdio},
    sync::Mutex,
};

use crate::lock_unpoisoned;

const WORD: &str = "--prepare-card";

static SECOND: Mutex<Option<Child>> = Mutex::new(None);

/// In the second run: does its work, and the program ends.
pub(crate) fn run_if_asked() {
    if std::env::args().nth(1).as_deref() != Some(WORD) {
        return;
    }
    crate::end_with_the_app();
    if let Err(why) = solver::gpu::programs::make_ready() {
        println!("nothing prepared: {why}");
    }
    std::process::exit(0);
}

/// Starts the second run. Without one the first solve makes what it needs.
pub(crate) fn start() {
    let Some(program) = crate::gpu_enabled()
        .then(|| std::env::current_exe().ok())
        .flatten()
    else {
        return;
    };
    let mut second = Command::new(program);
    second
        .arg(WORD)
        // it ends when this pipe closes, however this program ends
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW and BELOW_NORMAL_PRIORITY_CLASS
        std::os::windows::process::CommandExt::creation_flags(&mut second, 0x0800_4000);
    }
    *lock_unpoisoned(&SECOND) = second.spawn().ok();
}

/// Ends it if it still runs: a solve gets the whole card. What is missing then,
/// the solve makes for itself, and the next start the rest.
pub(crate) fn end() {
    if let Some(mut second) = lock_unpoisoned(&SECOND).take() {
        let _ = second.kill();
        let _ = second.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_solve_does_not_wait_for_the_second_run() {
        let long = Command::new("sleep").arg("600").spawn().unwrap();
        let id = long.id().to_string();
        *lock_unpoisoned(&SECOND) = Some(long);
        let start = Instant::now();
        end();
        assert!(start.elapsed() < Duration::from_secs(10));
        // (signal 0 only asks whether there is such a program)
        let there = Command::new("kill").args(["-0", &id]).output().unwrap();
        assert!(!there.status.success());
        end();
    }
}
