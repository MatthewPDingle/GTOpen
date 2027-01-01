//! The play from before the locks, beside a solve that has some
//! (`solver::without_locks`): what a status says of it, and whether there is
//! memory for it. Browse gets it along with each decision (`both`).

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use solver::without_locks::KeepsPlay;

/// What a status says of it. Nothing where the solve has no locks, or never ran
/// without them.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WithoutLocks {
    /// It is there, and this accurate (% of the pot) if that was measured.
    Kept { pct: Option<f64> },
    /// There was no memory for the copy, which takes so many MB.
    NoRoom { mb: f64 },
}

/// A solve is about to write over the play there is: keep that, if it is the
/// one without locks (`KeepsPlay::keep_play`). `pct` is its accuracy. The open
/// spot holds `held_mb` with its tree, and the solve that starts may take
/// `to_come_mb` more. `said` is what the status says by now.
pub(crate) fn keep(
    s: &mut impl KeepsPlay,
    pct: Option<f64>,
    (held_mb, to_come_mb): (f64, f64),
    said: Option<WithoutLocks>,
) -> Option<WithoutLocks> {
    let mb = s.play_bytes() as f64 / 1e6;
    let roomy = s.keep_play(pct, |_| crate::fits_beside(held_mb, to_come_mb + mb));
    match of(s) {
        None if !roomy => Some(WithoutLocks::NoRoom { mb }),
        // (said of a solve before this one, and still so)
        None => said.filter(|_| s.has_locks()),
        kept => kept,
    }
}

/// What to say of a save that was opened: `in_file` if it has such a play.
pub(crate) fn opened(s: &impl KeepsPlay, in_file: bool) -> Option<WithoutLocks> {
    let mb = s.play_bytes() as f64 / 1e6;
    of(s).or_else(|| in_file.then_some(WithoutLocks::NoRoom { mb }))
}

fn of(s: &impl KeepsPlay) -> Option<WithoutLocks> {
    let kept = s.kept()?;
    Some(WithoutLocks::Kept { pct: kept.pct })
}

/// Whether the play from before the locks goes along with a decision.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Also {
    #[default]
    No,
    /// Unless it is slow to work out, as on the flop of a big solve of four.
    IfQuick,
    Yes,
}

/// A decision that takes longer than this is not worked out twice unasked.
const QUICK: Duration = Duration::from_secs(2);

/// What `look` finds in the solve, and in the play from before its locks where
/// that is kept and `also` wants it.
pub(crate) fn both<S: KeepsPlay, R>(
    s: &mut S,
    also: Also,
    look: impl Fn(&mut S) -> Result<R, String>,
) -> Result<(R, Option<R>), String> {
    let start = Instant::now();
    let now = look(s)?;
    let wanted = match also {
        Also::No => false,
        Also::IfQuick => start.elapsed() < QUICK,
        Also::Yes => true,
    };
    let before = match wanted {
        true => s.without_locks(look).transpose()?,
        false => None,
    };
    Ok((now, before))
}

/// Why a question about it alone gets no answer.
pub(crate) const GONE: &str = "There is no play from before the locks to show.";
