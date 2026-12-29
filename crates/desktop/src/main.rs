//! The installed GTOpen app, for Windows and macOS.
//!
//! GTOpen is a server and a page in the browser. This program stands for both:
//! opening it starts the server and shows the page, opening it again shows the
//! page again, and quitting it ends the server. On Windows it is an icon beside
//! the clock, on a Mac an app in the Dock.
//!
//! A copy built from the source does not use it (`GTOpen.cmd`, `start.sh`). How
//! the installers are made: `docs/agents/releases.md`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod first_copy;
// (Linux only checks and tests these two)
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod places;
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod server;
#[cfg(any(windows, target_os = "macos"))]
mod ui;

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    ui::run();
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("The installed app is for Windows and macOS. Start GTOpen with ./start.sh here.");
    std::process::exit(1);
}
