// REPORTS "New report" form: the words it shows about a run that has not
// started yet. No DOM here; tools/test_report_form.mjs.
//
// A report solves the spot in SETUP on many flops, one report at a time. The
// form says which spot that is, how long it will likely take (the server's
// guess from an earlier report: POST /api/reports/estimate), what of it does not
// fit on the graphics card (POST /api/reports/card) and, while a report runs,
// adds the new one to a queue (POST /api/reports/queue).

import { positionLabel, spotSeats } from './positions.js';
import { extraLabel } from './postflop_ev.js';

const num = x => (Number.isFinite(+x) ? String(+(+x).toFixed(2)) : '?');

/** The spot a report would run, in one line: "BB vs BTN · pot 20.5 · stack 89.75 · 5% rake". */
export function spotLine(spot) {
  if (!spot) return '';
  const rake = +spot.rake_pct > 0 ? ` · ${num(spot.rake_pct)}% rake` : '';
  const extra = extraLabel(spot) && ` · ${extraLabel(spot)}`;
  if (Array.isArray(spot.ranges)) {
    const stacks = [...new Set((spot.stacks || []).map(num))].join(' / ');
    return `${spotSeats(spot).join(' · ')} · pot ${num(spot.starting_pot)} · stack${stacks.includes('/') ? 's' : ''} ${stacks}${rake}${extra}`;
  }
  const who = `${positionLabel(spot.positions, 0)} vs ${positionLabel(spot.positions, 1)}`;
  return `${who} · pot ${num(spot.starting_pot)} · stack ${num(spot.effective_stack)}${rake}${extra}`;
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
 * basis, from}}): {text, tip, rough}, or null when the server has nothing to go by
 * (with three players that is said, since two-player reports do not count).
 */
export function estimateLine(reply, { three = false } = {}) {
  const e = reply?.estimate;
  if (three && reply && !e) {
    return {
      text: 'No earlier three-player report to judge the time by',
      rough: false,
      tip: 'Three players take much longer than two. Once a flop is finished, the line under this form says how much time is left; STOP keeps the finished flops.',
    };
  }
  if (!e || !(e.seconds >= 0)) return null;
  const words = durationWords(e.seconds);
  if (!words) return null;
  const from = e.from ? `“${e.from}”` : 'an earlier report';
  if (e.basis === 'same') {
    return { text: `Takes about ${words}`, rough: false, tip: `Going by ${from}, a report of this same spot on this PC.` };
  }
  return {
    text: `Takes roughly ${words}`,
    rough: true,
    tip: `Going by ${from}, the newest report on this PC. It is another spot or another kind of run, so this is only a rough guide.`,
  };
}

/**
 * The form's warning that the graphics card cannot hold all of a run: {text,
 * tip, now}, or null when it can or there is none. `reply` is the answer of
 * POST /api/reports/card ({short: null | {flops, over, after, step, need_gb,
 * room_gb, room}}, report_card.rs), `body` the run it was asked about. `now`:
 * an empty card would do better.
 */
export function cardWarning(reply, body) {
  const s = reply?.short;
  if (!s || !(s.over + s.after > 0)) return null;
  const why = s.step === 'why';
  const step = why ? 'the second solve for WHY' : 'the answer to the player model';
  const upTo = why ? 'up to ' : '';   // only a flop where a player bets nearly always gets one
  const flops = n => (n < s.flops ? `${n} of the ${s.flops} flops` : `all ${n} flops`);
  const card = s.room === 'most' ? 'on your graphics card' : 'in what is free on your graphics card now';
  const there = `${num(s.room_gb)} GB`;
  const room = { others: `${there} is free`, beside: `the solve that is running leaves ${there}` }[s.room] || `GTOpen can use ${there}`;
  const one = s.over === 1;
  const slower = 'on the processor, many times slower';
  // the line on the form is short: the rest is in its tip and in RUN REPORT's question
  let short = s.over && s.over === s.flops ? `none of the ${s.flops} flops fits ${card}, so all will run ${slower}`
    : s.over ? `${flops(s.over)} ${one ? 'does' : 'do'} not fit ${card} and will run ${slower}`
    : `on ${upTo}${flops(s.after)} ${step} does not fit ${card} and will run ${slower}`;
  if (body?.sweep) short = `with the smallest bet size, ${short}`;
  short = short[0].toUpperCase() + short.slice(1);
  const more = [
    s.over && s.after && `On ${upTo}${s.after} more, ${step} does not fit either`,
    `${s.over && !one ? 'They need' : 'It needs'} up to ${num(s.need_gb)} GB of the card's memory, and ${room}`,
    s.room === 'others' && 'Closing other programs that use the card, such as a game, can help',
    s.room === 'beside' && 'It is quicker to start the report when that solve has ended',
    'Fewer bet sizes or narrower ranges make a flop smaller',
    s.after && why && 'Without Explain the bets (WHY) there is no second solve',
    s.after && body?.villain?.trust < 1 && 'At 100% trust the answer to the player model needs less',
    'The results are as accurate either way',
  ];
  return { text: `${short}.`, tip: more.filter(Boolean).map(line => `${line}.`).join(' '), now: s.room !== 'most' };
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
