// LOCKS ON / OFF in Browse: the play from before the locks beside the one
// solved with them. The server keeps it and sends it along with each decision
// (crates/solver/src/without_locks.rs). node tools/test_without_locks.mjs
import { sizeText } from './preflop_memory.js';

/** The server level that keeps it. */
export const WITHOUT_LOCKS_LEVEL = 88;

/** What the switch in the LOCKS line can do: null when it is not there, else
 *  { why }, the words for why OFF is greyed, or '' when it works.
 *  `locks`: how many there are. `pending`: one changed since the last solve.
 *  `here`: the play from before them came with the decision on screen. `st`:
 *  the last status. `sizes`: other bet sizes are on screen. */
export function lockSwitch({ level, locks, pending, here, st, sizes }) {
  if ((level ?? 0) < WITHOUT_LOCKS_LEVEL || !locks) return null;
  const said = st?.without_locks;
  const kept = here || !!said?.kept;
  if (pending) return kept ? { why: 'Solve again first. Then OFF shows the play from before all your locks.' } : null;
  if (sizes) return { why: 'These are other bet sizes, solved with your locks. Go back to the solve first.' };
  if (kept) return { why: '' };
  if (!st) return null; // nobody knows yet
  if (said?.no_room) {
    return { why: `There was not enough free memory to keep the play from before your locks: that takes ${sizeText(said.no_room.mb)}. With more memory free, remove the locks, solve, lock and solve again.` };
  }
  return { why: 'OFF shows the play from before your locks. This spot has none: it is there when you solve first, then lock, then solve again.' };
}

/** The tooltips of its two buttons. `key`: there is a keyboard to hold L on. */
export function switchTips({ st, key }) {
  const pct = st?.without_locks?.kept?.pct;
  return {
    on: 'The solve with your locks in place.',
    off: 'The play from before your locks and player models. Switch back and forth to see what they change: ' +
      'the locks stay, and nothing is solved again.' +
      (pct != null ? ` That play was solved to ${pct.toFixed(2)}% of the pot.` : '') +
      (key ? ' Hold the key L for a quick look.' : ''),
  };
}

/** A number before the locks, to stand in front of the one with them. '' when
 *  both read the same, or there is none. */
export function wasText(old, now, text) {
  return old == null || now == null || text(old) === text(now) ? '' : text(old);
}
