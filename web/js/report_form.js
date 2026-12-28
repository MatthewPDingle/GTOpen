// REPORTS "New report" form: the words it shows about a run that has not
// started yet. No DOM here; tools/test_report_form.mjs.
//
// A report solves the spot in SETUP on many flops, one report at a time. The
// form says which spot that is, how long it will likely take (the server's
// guess from an earlier report: POST /api/reports/estimate) and, while a
// report runs, adds the new one to a queue (POST /api/reports/queue).

import { positionLabel } from './positions.js';
import { prizeLabel } from './postflop_side_game.js';

const num = x => (Number.isFinite(+x) ? String(+(+x).toFixed(2)) : '?');

/** The spot a report would run, in one line: "BB vs BTN · pot 20.5 · stack 89.75 · 5% rake". */
export function spotLine(spot) {
  if (!spot) return '';
  const who = `${positionLabel(spot.positions, 0)} vs ${positionLabel(spot.positions, 1)}`;
  const rake = +spot.rake_pct > 0 ? ` · ${num(spot.rake_pct)}% rake` : '';
  const prize = prizeLabel(spot) && ` · ${prizeLabel(spot)}`;
  return `${who} · pot ${num(spot.starting_pot)} · stack ${num(spot.effective_stack)}${rake}${prize}`;
}

/** A length of time in words a person would say: "12 min", "1 h 20 min", "9 hours". */
export function durationWords(seconds) {
  const s = Number(seconds);
  if (!Number.isFinite(s) || s < 0) return '';
  if (s < 50) return 'under a minute';
  const min = Math.round(s / 60);
  if (min < 60) return `${min} min`;
  if (min < 600) {
    // to the nearest five minutes: an estimate is no more exact than that
    const rounded = Math.round(min / 5) * 5;
    const h = Math.floor(rounded / 60), m = rounded % 60;
    return m ? `${h} h ${m} min` : `${h} h`;
  }
  return `${Math.round(min / 60)} hours`;
}

/**
 * The form's time line from an estimate reply ({flops, estimate?: {seconds,
 * basis, from}}): {text, tip}, or null when the server has nothing to go by.
 */
export function estimateLine(reply) {
  const e = reply?.estimate;
  if (!e || !(e.seconds >= 0)) return null;
  const words = durationWords(e.seconds);
  if (!words) return null;
  const from = e.from ? `“${e.from}”` : 'an earlier report';
  if (e.basis === 'same') {
    return { text: `Takes about ${words}`, tip: `Going by ${from}, a report of this same spot on this PC.` };
  }
  return {
    text: `Takes roughly ${words}`,
    tip: `Going by ${from}, the newest report on this PC. It is another spot or another kind of run, so this is only a rough guide.`,
  };
}

/** One waiting report: "2 · BTN vs BB SRP · 95 flops · about 40 min". */
export function queueLine(entry, index) {
  const flops = `${entry.flops} flop${entry.flops === 1 ? '' : 's'}`;
  const kind = entry.kind === 'sweep' ? ' · best size' : '';
  const words = entry.estimate ? durationWords(entry.estimate.seconds) : '';
  const time = words ? ` · ${entry.estimate.basis === 'same' ? 'about' : 'roughly'} ${words}` : '';
  return `${index + 1} · ${entry.name} · ${flops}${kind}${time}`;
}

/** Time left on the running report, from its own pace so far; '' before the first flop is done. */
export function timeLeft(status) {
  if (!status || !(status.done > 0) || !(status.total > status.done)) return '';
  const words = durationWords((status.seconds / status.done) * (status.total - status.done));
  return words ? `${words} left` : '';
}

/** True when the server can queue reports (its status lists the queue). */
export const canQueue = status => Array.isArray(status?.queue);
