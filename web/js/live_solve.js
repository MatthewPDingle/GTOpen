// Browse while a solve is still running.
//
// Once a solve is close enough to read, the Setup/Solve Postflop page gives
// way to Browse and the solve goes on to its target underneath. The rules for
// when that may happen, the line over the grid and when the numbers are read
// again are here; app.js and browse.js only act on them.

/** Close enough to read, in percent of the pot. */
export const OPEN_AT = 1.5;
/** From here on single hands move only a little. The figure is what the whole
 *  strategy can lose, and that is small long before the hands are settled: on
 *  four turns a hand's play was off by up to a third on average at 1.5%, and by
 *  up to a seventh at 0.5% (against 0.05%). */
export const SETTLED = 0.5;
/** Nobody is taken off the page while they are using it: this long after the
 *  last click, key or scroll (ms). */
export const HANDS_OFF = 5000;
/** The page Browse may open from: the one the solve was started on. */
export const OPENS_FROM = 'setup';

/** How accurate what Browse would read now is (% of the pot): null when
 *  nothing was measured for it yet, and where the server does not say (an older
 *  one, and four players).
 *  `exploit_pct` will not do: it keeps the last solve's figure until the first
 *  check of a new one, and on a graphics card it is ahead of what can be read. */
export function shownPct(st) {
  return Number.isFinite(st?.shown_pct) ? st.shown_pct : null;
}

/**
 * What to do about opening Browse for the solve that is running:
 *  - 'open': now
 *  - 'wait': ask again at the next status
 *  - 'never': not for this solve any more
 * `target` is the solve's own aim (a coarser aim than OPEN_AT opens Browse
 * when it is met), `tab` the tab on screen, `busy` whether somebody is in the
 * middle of something there.
 */
export function openBrowse({ st, target, tab, busy }) {
  if (tab === 'browse') return 'never'; // there already: they know the way
  const running = st?.state === 'running';
  if (!running && st?.state !== 'done') return 'never'; // stopped or failed
  const pct = shownPct(st);
  const near = pct != null && pct <= Math.max(OPEN_AT, target > 0 ? target : 0);
  if (!near) return running ? 'wait' : 'never';
  if (tab !== OPENS_FROM) return 'never'; // they are somewhere else by choice
  if (busy) return running ? 'wait' : 'never';
  return 'open';
}

/** A tree is open and no round has been played on it: every decision is an
 *  even mix of its actions. Also a save of such a tree. */
export function neverSolved(st) {
  return !!st?.tree && st.state !== 'running' && !(st.iteration > 0);
}

/** 0.84 as "0.84%", 3.27 as "3.3%", 41.8 as "42%". */
export function pctText(pct) {
  return `${pct.toFixed(pct < 1 ? 2 : pct < 10 ? 1 : 0)}%`;
}

/**
 * The line over the grid while a solve runs: how accurate the numbers on
 * screen are ('' when there is nothing to say). `shown` is how accurate the
 * solve was when they were read, null when nothing had been measured by then;
 * `old` says that a solve has ended since.
 */
export function liveNote(st, target, shown, old = false) {
  if (!st) return '';
  if (!('shown_pct' in st)) { // nobody says (see shownPct), and nothing is read again before the end
    return st.state === 'running'
      ? 'The solve goes on. These numbers are from an earlier round and can still change; the final ones show when it is over.' : '';
  }
  if (st.state !== 'running') {
    if (!old || (st.state !== 'done' && st.state !== 'stopped')) return '';
    return `The solve has ended. These numbers are from ${shown == null ? 'before its first accuracy check'
      : `when it was at ${pctText(shown)} of the pot`}; the final ones follow.`;
  }
  // where the solve is by now: its last check, else the answer it goes on from
  const last = st.history?.length ? st.history[st.history.length - 1].exploit_pct : null;
  const now = last ?? shownPct(st) ?? shown;
  const to = target > 0 && target < now && pctText(target) !== pctText(now) ? ` to ${pctText(target)}` : '';
  if (shown == null) {
    if (now == null) return 'The accuracy is not measured yet, so these numbers can still change a lot.';
    return 'These numbers are from before the first accuracy check and can still change a lot. ' +
      `The solve is at ${pctText(now)} of the pot now and goes on${to}.`;
  }
  if (shown > 1.5 * now) {
    return `These numbers are from when the solve was at ${pctText(shown)} of the pot. It is at ${pctText(now)} now and goes on${to}.`;
  }
  const still = shown > OPEN_AT ? ' and still move a lot' : shown > SETTLED ? ', but how often a hand bets can still change a lot' : ' and still move a little';
  return `These numbers are accurate to ${pctText(shown)} of the pot${still}. The solve goes on${to}.`;
}

/** Is it time to read the decision on screen again? Only when the solve has
 *  been measured since (`pct` against `shown`), and never while a read is
 *  under way (`reading`): on a big flop one takes seconds. Reading may take no
 *  more than about a twentieth of the time, because it holds a solve on the
 *  processor up; a ninth while what is on screen is from the start or was four
 *  times as far off. A graphics card (`gpu`) plays on meanwhile, so there it is
 *  a third, and from twice as far off. */
export function rereadDue({ pct, shown, now, last, took, reading, gpu }) {
  if (reading || pct == null || pct === shown) return false;
  const old = shown == null || shown >= (gpu ? 2 : 4) * pct;
  return now - last >= Math.max(3000, (!old ? 20 : gpu ? 2 : 8) * (took || 0));
}
