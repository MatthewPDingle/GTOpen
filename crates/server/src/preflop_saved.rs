//! Which save on the disk holds the open Preflop Lab game as it is now. The
//! page shows its name: after a refresh, in a second window, on a phone.
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The save a game was written to or opened from.
#[derive(Clone)]
pub(super) struct PfSave {
    path: PathBuf,
    name: String,
    /// Size and time of the file: another one put in its place has others.
    file: (u64, SystemTime),
    /// The game's revision in it. Every solve, lock and change of the table
    /// moves the game on to the next one (`PfLockState`).
    revision: u64,
}

fn file_now(path: &Path) -> Option<(u64, SystemTime)> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.len(), file.modified().ok()?))
}

/// The name of the save at `path`, as the list of saves has it: macOS and
/// Windows open "a" for "A", and the file keeps the name it was given first.
fn listed_name(path: &Path) -> Option<String> {
    let name = |path: &Path| Some(path.file_stem()?.to_str()?.to_owned());
    let asked = name(path)?;
    // (a link has the name of another file there, some drives give none)
    let there = path.canonicalize().ok().and_then(|path| name(&path));
    let same = there.filter(|there| there.to_uppercase() == asked.to_uppercase());
    Some(same.unwrap_or(asked))
}

impl PfSave {
    /// The file at `path`, which holds the game at `revision`.
    pub(super) fn at(path: &Path, revision: u64) -> Option<Self> {
        Some(Self {
            path: path.to_owned(),
            name: listed_name(path)?,
            file: file_now(path)?,
            revision,
        })
    }

    /// Its name, if it still is that file and the game, now at `revision`, is
    /// still the one in it.
    pub(super) fn name(&self, revision: u64) -> Option<String> {
        let same = self.revision == revision && file_now(&self.path) == Some(self.file);
        same.then(|| self.name.clone())
    }
}
