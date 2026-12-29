//! Where the files that come with GTOpen are: the page (`web/`), the nets and
//! tables (`cache/`) and the change log.
//!
//! A copy built from the source runs in the repository's root and finds them
//! there. The installed app (`crates/desktop`) runs in a folder of the user's
//! own, so that `saves/` lands where an update never touches it, and says in
//! `GTOPEN_FILES` where the installer put the files.

use std::path::{Path, PathBuf};

/// The folder that holds the shipped files.
pub fn root() -> PathBuf {
    match std::env::var_os("GTOPEN_FILES").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from("."),
    }
}

/// A shipped file, such as `cache/leaf_net_v4.bin`.
pub fn shipped(path: &str) -> PathBuf {
    let file = root().join(path);
    // tests run from crates/solver and crates/server
    let from_crate = Path::new("../..").join(path);
    if !file.exists() && from_crate.exists() {
        return from_crate;
    }
    file
}

/// Whether this is the installed app, not a copy built from the source.
pub fn installed() -> bool {
    std::env::var_os("GTOPEN_FILES").is_some_and(|dir| !dir.is_empty())
}
