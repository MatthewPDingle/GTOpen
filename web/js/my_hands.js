// The MY HANDS tab: played hands from a hand history file, checked against
// the solve, the costliest mistakes first.
//
// A file is read in the browser (`hand_history.js`) and kept on the server as
// a session (`/api/hands/*`, saves/hands/, never in git). CHECK walks every
// hand down the game open in the Preflop Lab (`walkPreflop`), then the
// server's hands worker solves the flop of every hand that two players took
// there and prices each of the user's decisions (`crates/server/src/hands.rs`).
// The arithmetic and the words are in `hand_check.js` and `hand_words.js`;
// this file is the page.
//
// A session's document (the page owns it, the server only stores it):
//   { v, name, file, added, bb, hands: [...], game, pre: { id: {decisions,
//     cut, end} }, skips: { id: why }, jobs: { id: job }, ranges: [...],
//     summary }
// A session of hands typed in one by one (live_page.js) has `title`, the name
// people read (the server keeps only plain letters in `name`), and `live`, the
// table they were played at; its hands say `typed`.
// A job's two ranges are kept once in `ranges` ('#3', or '#3+AsQd:0.05' with
// the user's own cards added), since many hands reach the flop by one line.

import { api } from './api.js';
import { mostlyTour, readHistory, sessionLabel, usualBb } from './hand_history.js';
import { siteNumber, textOf } from './hand_sites.js';
import {
  walkPreflop, flopJob, handScore, regraded, sessionSummary, counted,
  gameNotes, gameFit, STREET_NAME, bbText, NOISE_BB, ADDED_WEIGHT, browseMenus, browseCell,
} from './hand_check.js';
import { writtenOver } from './file_name.js';
import { preWords, timeline, num } from './hand_words.js';
import { replayFrames, stepWords, frameOfMine, handNet, netText, uncalled } from './hand_replay.js';
import { tableHtml, cardHtml as card, cardsHtml as cards } from './hand_table.js';
import { leaksOf, sortLeaks, statsOf, GROUPS, CHART_SPOTS, chartSpots, chartOf, chartWords } from './hand_leaks.js';
import { textOn } from './cell_text.js';
import { lacksWhy, oldRules } from './hand_why.js';
import { lacksOdds, oddsLevel, bareOdds, lacksCutEq, moneyAt, CUT_EQ_LEVEL } from './hand_odds.js';
import { evMode } from './postflop_ev.js';
import { WHO_LEVEL, lacksWho } from './hand_who.js';
import { THREE_LEVEL, browseThree, spotOf, threeJob, threeOnFlop } from './hand_three.js';
import { SIZES_LEVEL, lacksSizes } from './hand_sizes.js';
import { ANSWER_LEVEL, canAnswer } from './hand_answer.js';
import { SPANS, TREND_HANDS, periodsOf, trendsOf, niceTop, shortDay } from './hand_trend.js';
import { NUMBERS, FEW, poolOf, median, modelOf } from './hand_pool.js';
import {
  handPanel, verdictOf, lossClass, youHtml, solveWords, barHtml, decisionTip, whyLevel, RULES_LEVEL,
} from './hand_panel.js';
import { initLivePage, PHONE } from './live_page.js';
import { sideGameName, usesSevenDeuce } from './preflop_side_game.js';
import { EV_SERVER_LEVEL } from './preflop_ev_grid.js';
import {
  emptyFilter, keeps, anyOn, isOn, KINDS, kindText, toggle, toggleShape, SHAPES, gridClass, pickCounts, seatsOf, daysOf, dayBefore,
  POTS, PARTS, FLOPS, STREETS, LOSSES, NOTES,
} from './hand_filter.js';
import { TAGS, NOTE_MAX, markOf, changed, isMarked, markWords } from './hand_mark.js';
import { timeLeft } from './time_left.js';

/** Said where a hand typed in has no ending. */
const NO_END_TYPED = 'You did not say who won this hand. CHANGE THIS HAND adds it.';
/** Said where a hand has no ending: one read in before 1.48 gets it from its file (`fillEnds`), one
 *  whose file does not tell (`end` null: cut off, or sums that do not add up) never does. */
const NO_END = 'How this hand ended is not stored yet. Drop your hand history file on My Hands again and it is added. Nothing is checked again.';
export const noEnd = h => (h.typed ? NO_END_TYPED : h.end === null ? `How this hand ended cannot be read from its file${h.odd ? `: ${h.odd}` : ''}.` : NO_END);
/** The RESULT column's heading tip. */
const NET_TIP = 'What you won or lost in the hand, in big blinds: what you took from the pot less what you put in. Click to sort by it, biggest loss first.';
/** How long after the last key a note is saved, and after how long a save
 *  that found no GTOpen is tried again, in ms. */
const NOTE_WAIT = 700, NOTE_AGAIN = 5000;
/** The server that keeps tags and notes. */
const NOTE_LEVEL = 41;
/** Rows drawn before SHOW ALL is pressed. */
const ROWS_SHOWN = 200;
/** Leaks drawn before SHOW ALL is pressed. */
const LEAKS_SHOWN = 12;
/** The gap between the user and the solve is drawn from this many points,
 *  and drawn as a big one from that many. */
const GAP_SHOWN = 0.05, GAP_BIG = 0.12;

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pc = x => `${Math.round((x || 0) * 100)}%`;

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
/** '2026-12-06 20:15' as '6 Dec 2026'. */
export function dayText(date) {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(date || '');
  return m ? `${+m[3]} ${MONTHS[+m[2] - 1]} ${m[1]}` : '';
}
/** '2026-12-06 20:15:09' as '6 Dec 2026 at 20:15', the clock as the file has it. */
export function whenText(date) {
  const t = /^\d{4}-\d{2}-\d{2} (\d{2}:\d{2})/.exec(date || '');
  return dayText(date) + (t ? ` at ${t[1]}` : '');
}
/** A hand's date as a number that sorts by time (0 for none). */
export function dateKey(date) {
  return +String(date || '').replace(/\D/g, '').slice(0, 14).padEnd(14, '0') || 0;
}

/** "6 Dec 2026", or "3 Mar to 10 Dec 2026" for hands of more than one day. */
export function daysText(dates) {
  const days = dates.map(d => (d || '').slice(0, 10)).filter(Boolean).sort();
  const a = dayText(days[0]), b = dayText(days.at(-1));
  if (!a || a === b) return a;
  // the year once when both days are in it
  return `${days[0].slice(0, 4) === days.at(-1).slice(0, 4) ? a.slice(0, -5) : a} to ${b}`;
}

/** What a file's reading left out, in a sentence or two ('' for nothing). */
export function leftOutText({ skipped = 0, left = {} } = {}) {
  const many = (n, one, more) => `${n.toLocaleString('en-US')} ${n === 1 ? one : more}`;
  const games = [left.bomb ? many(left.bomb, 'bomb pot', 'bomb pots') : '', left.other ? many(left.other, 'hand of another game', 'hands of other games') : ''].filter(Boolean);
  return [
    games.length ? `Left out: ${games.join(' and ')}. My Hands checks no-limit hold’em.` : '',
    skipped ? `${many(skipped, 'hand', 'hands')} in the file could not be read.` : '',
  ].filter(Boolean).join(' ');
}

/**
 * The hands of a file that no other session holds. `known` maps a hand's id
 * to where it already is, `{ name, odd }` (see `knownFrom`). A hand an older
 * session could not read (`odd` there) and this reading can is taken again:
 * a better reader should not be shut out by its own past.
 * Returns `{ fresh, repeats, names }`, the names by how many repeats each holds.
 */
export function newHands(hands, known) {
  const fresh = [], by = new Map();
  let repeats = 0;
  for (const h of hands) {
    const at = known?.get(h.id);
    if (!at || (at.odd && !h.odd)) { fresh.push(h); continue; }
    repeats++;
    by.set(at.name, (by.get(at.name) || 0) + 1);
  }
  return { fresh, repeats, names: [...by].sort((a, b) => b[1] - a[1]).map(([name]) => name) };
}

/** Adds one session's hands to the `known` map of `newHands`; the first session to hold a hand keeps it. */
export function knownFrom(known, name, hands) {
  for (const h of hands || []) {
    const at = known.get(h.id);
    if (!at || (at.odd && !h.odd)) known.set(h.id, { name, odd: !!h.odd });
  }
  return known;
}

/** What a drop skipped as already there, in a sentence ('' for nothing). `all`: the file held nothing else. */
export function repeatsText(repeats, names = [], all = false) {
  if (!repeats) return '';
  const n = repeats.toLocaleString('en-US');
  const where = names.length === 1 ? `“${names[0]}”` : names.length > 1 ? `${names.length} other sessions` : 'My Hands';
  if (all) {
    return `Nothing new: ${repeats === 1 ? 'the hand in that file is' : `all ${n} hands in that file are`} already in ${where}. ` +
      `To read ${repeats === 1 ? 'it' : 'them'} in again, delete ${names.length > 1 ? 'those sessions' : 'that session'} first.`;
  }
  return `${n} ${repeats === 1 ? 'hand' : 'hands'} already in ${where} ${repeats === 1 ? 'was' : 'were'} skipped.`;
}

/**
 * Puts how a hand ended (`end`: the shown cards, who took the pot) on the
 * hands of a session that have none, from a new reading of their file (`read`:
 * hand id to hand). A session read in before the reader kept the ending gets
 * it this way without losing what was checked. Returns how many it filled.
 */
export function fillEnds(hands, read) {
  let n = 0;
  for (const h of hands || []) {
    const end = !h.end && read?.get(h.id)?.end;
    if (end) { h.end = end; n++; }
  }
  return n;
}

/** What `fillEnds` did, in a sentence ('' for nothing). */
export function endsText(n, names = []) {
  if (!n) return '';
  const where = names.length === 1 ? `“${names[0]}”` : `${names.length} sessions`;
  return `${n === 1 ? 'The hand' : `${n.toLocaleString('en-US')} hands`} in ${where} now ${n === 1 ? 'shows' : 'show'} how ${n === 1 ? 'it' : 'they'} ended, at the last step of the replay. What was checked is kept.`;
}

/** A session name the server keeps as it is (letters, digits, space, - _). */
export function cleanName(text) {
  return String(text || '').replace(/[^\p{L}\p{N} _-]/gu, ' ').replace(/\s+/g, ' ').trim().slice(0, 70);
}

/** A count as it is read: 2,104. */
const many = n => Math.round(n || 0).toLocaleString('en-US');

/** How long one flop takes, in words: "38 s a flop", "2.4 min a flop". */
export function paceText(seconds) {
  if (!(seconds > 0)) return '';
  if (seconds < 9.95) return `${Math.max(0.1, seconds).toFixed(1)} s a flop`;
  return seconds < 90 ? `${Math.round(seconds)} s a flop` : `${(seconds / 60).toFixed(1)} min a flop`;
}

/** Note where a running check stands, for the pace: `marks` holds {done,
 *  seconds} (the server's count and solve clock) each time the count moved,
 *  for about the last two minutes of solving. Returns the list to keep. */
export function notePace(marks, done, seconds) {
  const last = marks?.[marks.length - 1];
  if (!last || done < last.done || seconds < last.seconds) return [{ done, seconds }];
  if (done === last.done) return marks;
  const kept = marks.filter(m => seconds - m.seconds <= 120);
  return [...(kept.length ? kept : [last]), { done, seconds }];
}
/** Seconds a flop over about the last minute of solving (the last flop alone
 *  when it took longer), or null until the count has moved while the page
 *  watched. The server's average over the whole check says little once the
 *  quickest flops are done. */
export function recentPace(marks) {
  if (!marks || marks.length < 2) return null;
  const last = marks[marks.length - 1];
  let first = marks.find(m => last.seconds - m.seconds <= 60);
  if (!first || first === last) first = marks[marks.length - 2];
  const n = last.done - first.done, t = last.seconds - first.seconds;
  return n > 0 && t > 0 ? t / n : null;
}

/** How long something has run, in words: "40 s", "12 min", "3.2 hours". */
export function ranText(seconds) {
  if (!(seconds > 0)) return '';
  if (seconds < 90) return `${Math.max(1, Math.round(seconds))} s`;
  if (seconds < 3600 * 1.5) return `${Math.round(seconds / 60)} min`;
  return `${(seconds / 3600).toFixed(1)} hours`;
}

/**
 * A running check in a few words, for the top bar and the session list:
 * "checking hands · flop 13 of 2,104". `run` is the page's own record of it.
 */
/** How the flops of a check are solved, as kept between visits: the order
 *  ('quickest' first, or the 'file' order), whether a flop may be solved on
 *  the processor (`gpuOnly` says no), and whether the flops that three
 *  players saw are solved too (`three`, unless the user took the tick away). */
export function readOpts(text) {
  let o = {};
  try { o = JSON.parse(text || '{}') || {}; } catch { /* the defaults */ }
  return { order: o.order === 'file' ? 'file' : 'quickest', gpuOnly: o.gpuOnly === true, three: o.three !== false };
}
/** Which blocks of an opened hand are folded to their one line, as kept
 *  between visits: `odds` the ODDS block, `why` the WHY blocks (all of them
 *  together, since a step has its own). Open unless the user folded them. */
export function readFold(text) {
  let o = {};
  try { o = JSON.parse(text || '{}') || {}; } catch { /* nothing folded */ }
  return { odds: o.odds === true, why: o.why === true, sizes: o.sizes === true, answer: o.answer === true };
}
/** The server level that takes the order and GPU only with a run. */
export const OPTS_LEVEL = 18;

/** Seconds a running check still needs, or null while nothing says. With
 *  the flops sized up (`work`, the share of the work done) the clock goes by
 *  size, because the quickest-first order keeps the long solves for the end. */
export function secondsLeft(run) {
  // (flops left out as too big took no time: they say nothing about the rest)
  if (!run || !(run.done > (run.left || 0)) || !(run.seconds > 0)) return null;
  if (run.work > 0) return run.seconds * (1 - Math.min(run.work, 1)) / run.work;
  return (run.total - run.done) * run.seconds / run.done;
}

/** What the server says of the flop on the solver, for the run the page follows
 *  (`run`, as it was): `slow` it takes a while, so it has something to say on the
 *  way, `flopPct` how close it is by now, `flopGoal` how close it is to get and
 *  `flopLeft` the seconds it still takes. Once such a flop is solved the server
 *  is silent: its hand is being read then. */
export function flopBits(run, st) {
  const slow = st.flop_left >= 10 || (run?.slow === true && run.hand === st.hand);
  return { slow, flopPct: st.flop_pct ?? null, flopGoal: st.flop_goal ?? null, flopLeft: st.flop_left ?? (slow && st.flop_pct == null ? 0 : null) };
}

/** The same as `secondsLeft` with what the flop on the solver says of itself
 *  (`flopLeft`): the last one's own time is all there is, and with more to come
 *  it takes at least that long. */
export function checkLeft(run) {
  const all = secondsLeft(run), own = run?.flopLeft;
  if (own == null) return all;
  if (isLast(run)) return Math.max(own, 1);
  return all == null ? null : Math.max(all, own);
}
const isLast = run => run.done + 1 >= run.total;

/** The time left in words, and its tip: of the whole check, or of the flop on
 *  the solver while nobody can say more. */
export function leftText(run) {
  // (seconds, but minutes where the user's own rare play is solved on)
  if (run?.slow && run.flopPct == null && isLast(run)) {
    return ['finishing this hand', 'The flop is solved, and your decisions are being priced. A play the solve hardly makes is solved on first, which takes longer.'];
  }
  const all = timeLeft(checkLeft(run));
  if (run?.slow && run.flopPct != null && run.flopLeft != null && (!all || isLast(run))) {
    const goal = run.flopGoal == null ? '' : ` It ends at ${+run.flopGoal.toFixed(2)}%.`;
    return [all || `${timeLeft(Math.max(run.flopLeft, 1))} for this flop`,
      `A guess from how this flop has gone so far. A perfect opponent could still win ${run.flopPct.toFixed(2)}% of the pot from its solve.${goal}`];
  }
  // quickest first: the flops to come are bigger than the ones done
  return [all, all && run.work > 0 && run.done > 0 ? 'The quickest flops are solved first, so the ones still to come take longer each. The time left goes by their size, not their number.' : ''];
}

/** How full the progress bar of a check is, 0 to 1: the share of the flops
 *  that are done, so it agrees with "flop 216 of 1,395" beside it (Pan,
 *  2026-12-11: a bar that went by the size of the flops stood near empty with
 *  a sixth of them solved). The time left is what goes by size. */
export function barShare(run) {
  if (!run || run.sizing || !(run.total > 0)) return 0;
  return Math.min(Math.max(run.done / run.total, 0), 1);
}

export function busyText(run) {
  if (!run) return '';
  if (run.phase === 'pre') return 'checking hands · before the flop';
  if (run.sizing) return 'checking hands · sizing up the flops';
  return `checking hands · flop ${many(Math.min(run.done + 1, run.total))} of ${many(run.total)}`;
}

// ------------------------------------------------------------ ranges --

// The job as the server takes it: the ranges written out.
function unpackJob(job, ranges, withLab = false) {
  const full = ref => {
    if (typeof ref !== 'string' || ref[0] !== '#') return ref;
    const [ix, add] = ref.slice(1).split('+');
    return (ranges[+ix] || '') + (add ? `,${add}` : '');
  };
  const { added, lab, ...rest } = job;
  if (job.three) {
    // (three players: nothing for SHARE SOLVES)
    const { spot } = job.three;
    return { ...rest, three: { ...job.three, spot: { ...spot, ranges: spot.ranges.map(full) } } };
  }
  const out = { ...rest, spot: { ...job.spot, range_oop: full(job.spot.range_oop), range_ip: full(job.spot.range_ip) } };
  // the Preflop Lab export the flop was built from, untouched: with SHARE
  // SOLVES on, the server gives that situation to the pool on a new random
  // flop (it looks at nothing of the hand itself)
  // (a session checked before the switch names the export it found later,
  // in `lab.oop` / `lab.ip`: the Lab's solve may have moved on since)
  const ref = r => (typeof r === 'string' && r[0] === '#' ? ranges[+r.slice(1).split('+')[0]] : null);
  const [oop, ip] = lab?.oop ? [ref(lab.oop), ref(lab.ip)] : [ref(job.spot.range_oop), ref(job.spot.range_ip)];
  if (withLab && lab && oop && ip) out.lab = { range_oop: oop, range_ip: ip, pot_bb: lab.pot_bb, stack_bb: lab.stack_bb };
  return out;
}

// --------------------------------------------------------------- rows --

/** The tag of a hand whose flop was left out by GPU only. */
const TOO_BIG = 'too big for the GPU';

/**
 * The line under a checked hand whose flop could not be solved again: the
 * server keeps the earlier check and puts the failure beside it
 * (`refresh_failed`, hands.rs). `{ text, tip }`, or null when there is none.
 */
export function refreshNote(flop) {
  const f = flop?.ok ? flop.refresh_failed : null;
  if (!f) return null;
  const why = f.error ? `${f.error[0].toUpperCase()}${f.error.slice(1)}${/[.!?]$/.test(f.error) ? '' : '.'} ` : '';
  return f.left
    ? { text: 'This flop did not fit on the graphics card, so it was not solved again. The earlier check is kept.',
      tip: `${why}Try again once other programs have let go of the card. Untick GPU only to solve it on the processor, which is slow.` }
    : { text: 'This flop could not be solved again. The earlier check is kept.', tip: `${why}You can try again.` };
}

/**
 * One row per hand: the hand, its score, and its decisions in order with
 * what was said about each (`entries[i].d`, missing where nothing was
 * checked). `running`: the ids of the hands whose flops a check solves (a Set),
 * or true for a check that another page started, which does not say them.
 * `three` says what a check does with the flops of three players:
 * solves them ('on'), leaves them to the button under each hand ('off'), or
 * cannot solve them (null, an older GTOpen program). `waits`: the hand's flop
 * is one CHECK THE REST would solve. Pure: the page and the session list both
 * use it.
 */
export function rowsOf(doc, results, running = false, three = null) {
  const now = part => (part?.decisions ? { ...part, decisions: part.decisions.map(regraded) } : part);
  return (doc.hands || []).map((hand, n) => {
    const pre = now(doc.pre?.[hand.id] || null);
    const job = doc.jobs?.[hand.id] || null;
    // a flop left out as too big for the graphics card is not solved yet:
    // the row says why, and CHECK THE REST tries it again
    const got = job ? results?.[hand.id] || null : null;
    const flop = got?.left ? null : now(got);
    // a flop of three: one a session checked before they were solved has too
    const of3 = !!job?.three || (!job && threeOnFlop(hand, pre));
    // the worker names the player whose bet ended the check by their place
    if (flop?.cut && job?.three) flop.cut = { ...flop.cut, pos: job.three.spot.seats[flop.cut.seat] };
    const score = pre ? handScore(hand, pre, flop, doc.skips?.[hand.id]) : null;
    const entries = timeline(hand);
    const before = pre?.decisions || [], after = (flop?.ok && flop.decisions) || [];
    let i = 0, j = 0;
    for (const e of entries) e.d = (e.street === 'pre' ? before[i++] : after[j++]) || null;
    // the check ended at a bet of the other player that the solve hardly
    // makes: the user's answer to it is the first decision left unchecked,
    // and ODDS reads the cut's equity there (bareOdds)
    if (flop?.ok && flop.cut?.who === 'other') {
      const next = entries.find(e => e.street !== 'pre' && !e.d);
      if (next && next.street === flop.cut.street) next.cut = flop.cut;
    }
    let worst = null;
    for (const e of entries) if (e.d && counted(e.d) > 0 && (!worst || counted(e.d) > counted(worst.d))) worst = e;
    let tag = score?.tag || null, why = score?.why || null;
    // typed in after the session was checked
    if (doc.pre && !pre) { tag = 'not checked yet'; why = 'This hand was typed in after the others were checked. CHECK THE NEW HANDS checks it.'; }
    const solving = running === true ? !of3 || three === 'on' : !!running && running.has(hand.id);
    if (score && of3 && !flop && !got?.left && three !== 'on' && !solving) {
      tag = 'preflop only';
      why = three ? 'Three players saw this flop, and those are left out of the check. CHECK THIS FLOP under the hand solves this one alone.' : 'Three players saw the flop.';
    } else if (score && (job || of3) && !flop && (!tag || of3)) {
      if (got?.left) {
        tag = TOO_BIG;
        why = `${got.error || 'This flop is too big for the graphics card.'} It was left out because GPU only is ticked. CHECK THE REST tries it again, which helps once other programs have let go of the card. Untick GPU only to solve it on the processor, which is slow.`;
      } else {
        tag = solving ? 'flop being solved' : 'flop not solved yet';
        why = solving ? 'This hand’s flop is waiting for its solve.'
          : of3 ? 'Three players saw this flop, and it is not solved yet. CHECK THE REST solves it with the others, CHECK THIS FLOP solves it alone.'
            : 'The check stopped before this hand’s flop was solved. CHECK THE REST solves it.';
      }
    }
    const any = entries.some(e => e.d);
    const waits = !flop && (of3 ? three === 'on' : !!job);
    return { n, hand, score, entries, worst, lost: score?.lost || 0, net: handNet(hand), tag, why, job, flop, any, of3, waits };
  });
}

/** What the session list shows for a session, kept in its document. */
export function summaryOf(doc, rows) {
  const first = doc.hands?.[0];
  const base = { hands: doc.hands?.length || 0, date: first?.date || '', bb: doc.bb || 0, ...(doc.title ? { title: doc.title, typed: true, last: doc.hands?.at(-1)?.date || '', live: doc.live } : {}) };
  if (!doc.pre) return { ...base, checked: false };
  const sum = sessionSummary(rows.filter(r => r.score).map(r => r.score));
  const waiting = rows.filter(r => r.waits).length;
  return { ...base, checked: true, lost: sum.lost, per100: sum.per100, counted: sum.checked + sum.partly, waiting };
}

/** What makes the Lab's game the one it is: its rules, player models and locks. A
 *  short number (FNV-1a), because it is kept with every session. (Without a lock it
 *  is what it was before they counted.) */
const rulesOf = game => {
  const text = JSON.stringify([game.config, game.seats, ...(game.locks_mark ? [game.locks_mark] : [])]);
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36);
};

/** A preflop game whose seats can still gain more than this between them (bb a
 *  hand) gets a tag: ten times the target of a solve. */
export const ROUGH_GAP = 0.05;

/** What the seats that the solver plays can still gain, together (bb a hand);
 *  0 when it was not measured. Also 0 with a player model that rules only some
 *  of its seat's play: what the seat gives away there is in the sum. */
export function gameGap(game) {
  const part = s => !s.frozen && s.profile && s.profile.response?.adaptive_from == null && (s.profile.buckets || []).some(b => !b);
  return (game.seats || []).some(part) ? 0 : +game.publication?.gap_total || 0;
}

/** The tag of a game that is far from solved ('' for one that is close).
 *  `then`: what that means where it is shown, and what to do about it. */
export function roughTag(gap, then = 'So its play before the flop is rough, and so are the ranges it brings to the flop. Press RE-SOLVE in the Preflop Lab and let it run, then check your hands against it.') {
  if (!(gap > ROUGH_GAP)) return '';
  return ` <span class="mh-tag warn" data-tip="This game is only roughly solved: the seats the solver plays could still gain ${gap.toFixed(gap >= 1 ? 1 : 2)} bb a hand between them, and in a finished solve it is less than 0.005. ${then}">rough solve</span>`;
}

// The game a check ran against, in a few words.
function gameInfo(game) {
  const cfg = game.config || {};
  const seats = cfg.positions?.length || 0;
  const ante = (+cfg.ante || 0) + (+cfg.bb_ante || 0);
  const models = (game.seats || []).some(s => s.profile || s.frozen);
  return {
    seats, positions: cfg.positions || [], stack: cfg.stack, ante: +cfg.ante || 0, bb_ante: +cfg.bb_ante || 0, iteration: game.iteration, models, locks: !!game.locks_mark, payouts: !!cfg.icm, sevenDeuce: usesSevenDeuce(cfg), rules: rulesOf(game), gap: gameGap(game),
    text: `${seats} seats, ${num(cfg.stack)} bb${ante ? `, ante ${num(ante)}` : ''}${cfg.icm ? `, tournament payouts${cfg.icm.bounties ? ' and bounties' : ''}` : ''}${sideGameName(cfg) ? `, ${sideGameName(cfg)}` : ''}`,
  };
}

/** The Lab still holds the game `was`, and did not solve it from the start
 *  again (it may have gone on). */
const sameGame = (was, now) => !!now && now.iteration >= was.iteration && rulesOf(now) === rulesOf(was);

/** The game `now` (gameInfo) is the one a session was checked against, `was`.
 *  A session checked before `rules` was kept knows its seats and depth alone,
 *  which a game with other raise sizes or another rake has too. */
const isGameOf = (was, now) => !!was && was.text === now.text && String(was.positions) === String(now.positions)
  && (was.rules === undefined || was.rules === now.rules);

/** The session was deleted on another page: an endpoint that an older program
 *  lacks is a 404 too. */
const isGone = e => e?.status === 404 && /no such session/.test(e.message);
/** A plain sentence for something that went wrong. */
function plain(e) {
  if (e?.plain) return e.message;
  if (e?.status === 0) return 'GTOpen is not answering. Is it still running?';
  if (isGone(e)) return 'This session is not there any more: it was deleted on another page.';
  if (e?.status === 404 || e?.status === 405) return 'This needs the newer GTOpen program: close GTOpen, start it again, then refresh this page.';
  const text = String(e?.message || e || 'something went wrong');
  return text.replace(/^\d{3} — /, '');
}
const say = text => Object.assign(new Error(text), { plain: true });

/** `fn` of a preflop line, asked once per line. */
const memo = fn => { const kept = new Map(); return path => { const k = path.join(','); if (!kept.has(k)) kept.set(k, fn(path)); return kept.get(k); }; };
/** What `walkPreflop` reads the open game with. `evs`: what each action is
 *  worth, for a walk that prices the user's decisions. */
const walker = (evs = () => Promise.resolve(null)) => ({
  node: memo(path => api.pfNode(path).then(v => ({ ...v, history: null, model_evidence: null }))),
  evs: memo(evs),
});
/** Keeps texts in `ranges` once each: `keep(text)` is a text's place there. */
function rangeBook(ranges) {
  const where = new Map(ranges.map((text, i) => [text, i]));
  return text => { if (!where.has(text)) { where.set(text, ranges.length); ranges.push(text); } return where.get(text); };
}
/** A job of three as the session keeps it: its ranges by their place. */
function bookThree(job, exp, keep) {
  job.three.spot.ranges = exp.ranges.map((text, i) => `#${keep(text)}${i === job.hero && job.added ? `+${job.combo}:${ADDED_WEIGHT}` : ''}`);
  return job;
}

const OPTS_KEY = 'gtopen-hands-opts';
const FOLD_KEY = 'gtopen-hands-fold';

export function initMyHands({ els, toast, openHand, openModel, namesLab = () => false }) {
  const store = typeof localStorage === 'undefined' ? null : localStorage;
  const S = {
    sessions: [], name: null, doc: null, results: {}, rows: [],
    // the user's own tags and notes, by hand id (hand_mark.js)
    marks: {},
    sort: { key: 'lost', dir: -1 }, open: null, all: false,
    filter: emptyFilter(), pop: null, counts: null, kept: null,
    // the view under the filters ('hands' the list, 'leaks', 'stats' you
    // against the solve, 'chart' the preflop chart, 'time' over time, 'them'
    // the opponents), how the leaks are grouped and sorted, and the leak or
    // stat whose hands the list shows
    view: 'hands', group: 'spot', lsort: { key: 'lost', dir: -1 }, lall: false, leak: null,
    // the preflop chart's spot (a key of CHART_SPOTS; null: the first that
    // came up) and, against an open, the seat that opened ('' any)
    cspot: null, cvs: '',
    // over time: the span of a bar ('sitting', 'week', 'month'; null: the
    // widest that gives three bars)
    tby: null,
    // the opponents: counted in this session or in all of them, whose hands
    // are read when they are asked for (`rows`: the same hands as the filters take them)
    pool: { all: false, hands: null, rows: null, seats: null, unread: 0, round: 0, reading: null, key: '', got: null },
    game: undefined, gameWhy: '', run: null, note: '', noteFor: null, old: false, addNote: '',
    opts: readOpts(store?.getItem(OPTS_KEY)), level: 0,
    // can this GTOpen use a graphics card at all? (an older one does not say)
    card: true,
    // the blocks of an opened hand the user folded to one line
    fold: readFold(store?.getItem(FOLD_KEY)),
  };
  const panel = handPanel({ level: () => S.level, fold: S.fold });
  const keepFold = () => { try { store?.setItem(FOLD_KEY, JSON.stringify(S.fold)); } catch { /* kept for this visit only */ } };
  const keepOpts = () => { try { store?.setItem(OPTS_KEY, JSON.stringify(S.opts)); } catch { /* kept for this visit only */ } };
  // an older GTOpen program takes no order and no GPU only: the choice is not shown
  const canChoose = () => S.level >= OPTS_LEVEL;
  // without the part for graphics cards "GPU only" would stop every check
  const gpuOnly = () => S.card && S.opts.gpuOnly;
  // what a check does with the flops of three players (`rowsOf`)
  const three = () => (S.level < THREE_LEVEL ? null : S.opts.three ? 'on' : 'off');
  let stopAsked = false;

  // ---------------------------------------------------------- sessions --

  // a phone gets the upright table (hand_table.js)
  const phone = matchMedia(PHONE);
  phone.addEventListener('change', () => { if (S.open != null) render(); });

  /** What a session is called on the page. */
  const titleOf = name => S.sessions.find(s => s.name === name)?.summary?.title || (S.doc?.name === name && S.doc.title) || name;

  /** Reads the list. Returns what went wrong, null when nothing did: a request
   *  that fails leaves the list as it was. */
  async function loadSessions() {
    let wrong = null;
    try {
      const list = await api.handsList();
      S.sessions = list.sessions || [];
      S.card = list.card !== false;
      S.pool.hands = S.pool.rows = S.pool.seats = null; S.pool.round++;
      S.old = false;
      if (S.view === 'them' && S.pool.all && S.doc && !S.open) renderList();   // counts them again
    } catch (e) {
      wrong = e;
      S.old = e?.status === 404 || e?.status === 405;
      if (S.old) S.sessions = [];
    }
    renderSide();
    return wrong;
  }

  /** The line that says what went wrong: beside CHECK, or under the hand it
   *  is about (`id`), where its button was pressed. */
  function tell(text, id = null) { S.note = text; S.noteFor = id; }
  /** The same about the check of the session `name`. The user may have gone to
   *  another one meanwhile: then a message names it, and because that goes by
   *  itself the line is there when the session is opened the next time. */
  const missed = new Map();
  function told(name, text, id = null) {
    if (S.name === name) return tell(text, id);
    missed.set(name, [text, id]);
    toast(`“${titleOf(name)}”: ${text}`, true);
  }

  async function select(name) {
    closeMark();
    S.name = name; S.doc = null; S.results = {}; S.marks = {}; S.rows = []; S.open = null; S.step = null; S.all = false; tell('');
    S.filter = emptyFilter(); S.pop = null; S.leak = null; S.lall = false; S.cspot = null; S.cvs = ''; S.tby = null;
    renderSide(); render();
    if (!name) return;
    try {
      const asked = performance.now(), got = await api.handsGet(name);
      if (S.name !== name) return;
      S.doc = got.doc; S.results = got.results || {};
      takeMarks(got.notes, asked);
      rebuild();
      if (missed.has(name)) tell(...missed.get(name));
    } catch (e) {
      tell(plain(e));
      if (isGone(e)) await loadSessions();
    }
    missed.delete(name);
    renderSide(); render();
    refreshGame();
    // a check that ended while no page was open left its numbers out of the list
    // (what is left to solve is counted with the flops of three, whatever the choice is now)
    // (the server may hand a number back a hair off its last digit: that alone is no reason to write)
    const was = S.doc?.summary, left = S.rows.filter(r => !r.flop && (r.job || r.of3)).length;
    if (was?.checked && !S.run && (left < was.waiting || !(Math.abs(summaryOf(S.doc, S.rows).lost - was.lost) < 1e-6))) {
      const st = await api.handsStatus().catch(() => null);
      if (st && !st.running && S.name === name) await finish(name);
    }
  }

  const runningHere = () => !!S.run && S.run.name === S.name;
  function rebuild() {
    S.rows = S.doc ? withMarks(rowsOf(S.doc, S.results, runningHere() && (S.run.ids || true), three())) : [];
    S.counts = null;
  }

  // The game open in the Preflop Lab, for the line beside CHECK.
  async function refreshGame() {
    try {
      const game = await api.pfSession();
      if (game.state === 'running') { S.game = null; S.gameWhy = 'The Preflop Lab is solving. Hands can be checked when it has stopped.'; }
      else if (!(game.iteration > 0)) { S.game = null; S.gameWhy = 'The game in the Preflop Lab is not solved yet. Solve it there, then check the hands.'; }
      else { S.game = { ...gameInfo(game), config: game.config }; S.gameWhy = ''; }
    } catch (e) {
      S.game = null;
      S.gameWhy = e?.status === 400 ? 'No game is open in the Preflop Lab. Open or solve the game you play there, then check the hands.' : plain(e);
    }
    renderRun();
  }

  // ------------------------------------------------------------ import --

  // One drop at a time: the next one has to know the hands and the names the
  // one before it took, or both would become the same session.
  let adding = Promise.resolve();
  function addFiles(files) {
    const list = [...(files || [])];   // now: the box is emptied after the drop
    return (adding = adding.then(() => addNow(list)));
  }
  async function addNow(list) {
    if (!list.length) return;
    S.addNote = 'Reading…'; renderSide();
    try {
      const all = [], seen = new Set();
      const out = { skipped: 0, left: { bomb: 0, other: 0 } };
      for (const file of list) {
        const read = readHistory(textOf(await file.arrayBuffer()));
        out.skipped += read.skipped;
        out.left.bomb += read.left.bomb;
        out.left.other += read.left.other;
        for (const h of read.hands) if (!seen.has(h.id)) { seen.add(h.id); all.push(h); }
      }
      if (!all.length) throw say(leftOutText(out) ? `No hands to check in that file. ${leftOutText(out)}` : 'No hands found in that file. My Hands reads the hand histories of PokerStars, GGPoker, CoinPoker, Winamax, Betclic, Ignition, Bovada, Bodog, 888poker, partypoker, ACR and iPoker rooms.');
      if (!all.some(h => h.cards.length === 2)) throw say('The file has hands, but none shows your own cards, so there is nothing to check.');
      // a hand another session holds is not taken twice: a newer export of the
      // same table brings only its new hands, and no flop is solved again
      const wrong = await loadSessions();
      // without the list nobody knows which hands and names are taken: the
      // file would be written over the session it became before, check and all
      if (wrong) throw wrong;
      const docs = await sessionDocs();
      const known = new Map();
      for (const [name, doc] of docs) knownFrom(known, name, doc.hands);
      const { fresh: hands, repeats, names } = newHands(all, known);
      // a session read in before 1.48 does not know how its hands ended: the
      // file says, so a hand it holds gets its ending now and keeps its check
      const read = new Map(all.map(h => [h.id, h]));
      const ended = [];
      let endings = 0;
      for (const [name, doc] of docs) {
        const n = fillEnds(doc.hands, read);
        if (!n) continue;
        await api.handsSave(name, doc, false);
        if (S.name === name) { S.doc = doc; rebuild(); }
        endings += n;
        ended.push(name);
      }
      const ends = endsText(endings, ended);
      if (ended.includes(S.name)) render();
      const again = ends && !hands.length ? `Nothing new in that file. ${ends}` : [repeatsText(repeats, names, !hands.length), ends].filter(Boolean).join(' ');
      if (!hands.length) throw say(again);
      // named by the stakes most of the hands were played at (or as a
      // tournament), and their days
      const bb = usualBb(hands), label = sessionLabel(hands) || 'Hands';
      const day = daysText(hands.map(h => h.date)) || dayText(new Date().toLocaleString('sv'));   // (today on the user's own clock)
      let name = cleanName(`${label} ${day}`);
      const taken = S.sessions.map(s => s.name);
      for (let k = 2; writtenOver(taken, name); k++) name = cleanName(`${label} ${day} ${k}`);
      const doc = { v: 1, name, file: list.map(f => f.name).join(', ').slice(0, 200), added: new Date().toISOString(), bb, hands };
      doc.summary = summaryOf(doc, []);
      await api.handsSave(name, doc, true);
      S.addNote = [again, leftOutText(out)].filter(Boolean).join(' ');
      await loadSessions();
      live.leave();
      await select(name);
    } catch (e) {
      S.addNote = plain(e);
      renderSide();
    }
  }

  // ---------------------------------------------------- live hands --

  // A hand typed in (live_page.js) goes into a session of its own kind: a
  // new one, or the one the table's other hands are in. A changed hand takes
  // the old one's place under a new id, so nothing the check kept of the old
  // hand is read for the new one.
  let lastTyped = null;
  /** A session as it is now: this page's copy knows nothing of a hand that came
   *  in on another one (a phone beside the PC), and would write it away. */
  const sessionNow = name => api.handsGet(name);
  async function saveTyped({ hand, session, title, live, check: now, replaces }) {
    let name = session, doc, results = {}, mine = null;
    if (name) {
      // the check writes the session back when it has walked its hands before the flop
      if (S.run?.phase === 'pre' && S.run.name === name) throw say('This session is being checked. Try again in a moment.');
      if (replaces) mine = await marksOn(name, replaces);
      try { ({ doc, results = {} } = await sessionNow(name)); } catch (e) {
        if (isGone(e)) await loadSessions();
        throw Object.assign(say(plain(e)), { gone: isGone(e) });
      }
      const at = replaces ? doc.hands.findIndex(h => h.id === replaces) : -1;
      if (at >= 0) { doc.hands[at] = hand; dropChecked(doc, replaces); } else doc.hands.push(hand);
    } else {
      // the names as they are now: another page (a phone) may have begun this
      // evening's session since this one read the list, and would lose it here
      const list = await api.handsList().catch(e => { throw say(plain(e)); });
      const base = cleanName(title.replace(/\//g, '-')) || 'Live hands', taken = (list.sessions || []).map(s => s.name);
      name = base;
      let k = 2;
      for (; writtenOver(taken, name); k++) name = cleanName(`${base} ${k}`);
      doc = { v: 1, name, title: k > 2 ? `${title} (${k - 1})` : title, file: '', added: new Date().toISOString(), bb: hand.bb, hands: [hand] };
    }
    doc.live = live;
    doc.summary = summaryOf(doc, rowsOf(doc, results, false, three()));
    try { await api.handsSave(name, doc, !session); } catch (e) { throw say(plain(e)); }
    // the tag and the note are the user's own and go with a changed hand
    if (mine) {
      try { await api.handsNote(name, hand.id, mine); await api.handsNote(name, replaces, { tag: '', note: '' }); }
      catch (e) { toast(`The hand is saved, its tag and note are not. ${plain(e)}`, true); }
    }
    await loadSessions();
    lastTyped = name;
    if (now || replaces || S.name === name) {
      await select(name);
      if (now || replaces) S.open = hand.id;
      render();
    }
    if (now) void check('new');
    return { session: name, title: doc.title || name };
  }
  function dropChecked(doc, id) { for (const k of ['pre', 'skips', 'jobs']) if (doc[k]) delete doc[k][id]; }
  function changeTyped(id) {
    const hand = S.doc?.hands.find(h => h.id === id);
    if (hand?.typed && !S.run) openLive({ hand, session: S.name, live: S.doc.live });
  }
  async function deleteTyped(id) {
    const name = S.name;
    if (S.run || !S.doc?.hands.find(h => h.id === id)?.typed) return;
    try {
      const { hands } = (await sessionNow(name)).doc;
      if (hands.length === 1 && hands[0].id === id) return void remove(name);
      if (!confirm('Delete this hand?\n\nThe hand and what was checked of it are removed from GTOpen.')) return;
      // once more: the question may have stood there for a while
      const { doc, results = {} } = await sessionNow(name);
      doc.hands = doc.hands.filter(h => h.id !== id);
      dropChecked(doc, id);
      doc.summary = summaryOf(doc, rowsOf(doc, results, false, three()));
      await api.handsSave(name, doc, false);
      if (S.name === name) {
        Object.assign(S, { doc, results, open: null, step: null });
        rebuild();
        if (S.marks[id]) mark(id, { tag: '', note: '' });
      }
    } catch (e) {
      if (isGone(e) && S.name === name) return void await select(name);
      toast(plain(e), true);
    }
    await loadSessions();
    render();
  }
  // -------------------------------------------------- tag and note --

  // The user's own tag and note on a hand. One small mark stands in front of
  // the hand's number: a dot for a tag, a page for a note, in the tag's
  // color. A click on it opens the box to change both. The server keeps them
  // beside the session, hand by hand (`/api/hands/note`): only what changed is
  // sent, so two windows do not undo each other and a big session costs no more.
  const canMark = () => S.level >= NOTE_LEVEL;
  const withMarks = rows => { for (const r of rows) r.mark = markOf(S.marks[r.hand.id]); return rows; };
  const unsaved = new Map();   // session and hand id -> { name, id, change, timer, told }
  let sent = [];               // the same, gone out: `at`, when the server had it
  let writing = Promise.resolve();
  // What the server had, under what this page has changed. `asked`: when the
  // request for it went out. A change sent after that may not be in the reply.
  function takeMarks(notes, asked) {
    S.marks = { ...notes };
    sent = sent.filter(u => !(u.at < asked));
    for (const u of [...sent, ...unsaved.values()]) if (u.name === S.name) S.marks[u.id] = changed(S.marks[u.id], u.change);
  }
  function mark(id, change, wait = 0) {
    const key = JSON.stringify([S.name, id]), was = unsaved.get(key);
    clearTimeout(was?.timer);
    unsaved.set(key, { name: S.name, id, change: { ...was?.change, ...change }, told: was?.told, timer: setTimeout(() => sendMark(key), wait) });
    S.marks[id] = changed(S.marks[id], change);
    S.counts = null;
    const r = S.rows.find(x => x.hand.id === id);
    if (r) { r.mark = markOf(S.marks[id]); showMark(r); }
  }
  // one at a time, so that a later change never lands before an earlier one
  const sendMark = key => (writing = writing.then(async () => {
    const u = unsaved.get(key);
    if (!u) return;
    clearTimeout(u.timer);
    unsaved.delete(key);
    const out = { ...u, at: Infinity };
    sent.push(out);
    try { await api.handsNote(u.name, u.id, u.change); out.at = performance.now(); } catch (e) {
      sent = sent.filter(x => x !== out);
      // GTOpen is not answering (it is being restarted): kept, and tried again
      const again = !e?.status, now = unsaved.get(key);
      if (again) {
        clearTimeout(now?.timer);
        unsaved.set(key, { ...u, change: { ...u.change, ...now?.change }, told: true, timer: setTimeout(() => sendMark(key), NOTE_AGAIN) });
      }
      if (!again || !u.told) toast(again ? 'Your tag or note is not saved yet: GTOpen is not answering. It is tried again every few seconds.' : `Your tag or note could not be saved. ${plain(e)}`, true);
    }
  }));
  const sendMarks = () => Promise.all([...unsaved.keys()].map(sendMark));
  // the page is being closed or put away: what waits for the typing to stop goes now
  addEventListener('pagehide', () => { for (const [key, u] of unsaved) { unsaved.delete(key); clearTimeout(u.timer); void api.handsNote(u.name, u.id, u.change).catch(() => {}); } });
  document.addEventListener('visibilitychange', () => { if (document.hidden) void sendMarks(); });
  /** What a session's hand has now, another window's changes with it. */
  async function marksOn(name, id) {
    if (!canMark()) return null;
    await sendMarks();
    const m = (await api.handsGet(name, true)).notes?.[id];
    return m ? markOf(m) : null;
  }

  const MARK_ICON = {
    none: '<circle cx="7" cy="7" r="4" fill="none" stroke="currentColor" stroke-width="1.2"/>',
    tag: '<circle cx="7" cy="7" r="4.5" fill="currentColor"/>',
    note: '<path d="M2.5 1h6l3 3v9h-9z" fill="currentColor"/><path class="ln" d="M4.6 6h4.8M4.6 8.2h4.8M4.6 10.4h3" fill="none"/>',
  };
  const markIcon = m => `<svg viewBox="0 0 14 14" aria-hidden="true">${MARK_ICON[m.note ? 'note' : m.tag ? 'tag' : 'none']}</svg>`;
  const markClass = m => `mh-mk ${m.tag || 'plain'}${isMarked(m) ? ' has' : ''}`;
  const markLabel = m => (isMarked(m) ? `Tag and note. ${markWords(m)}` : 'Add a tag or a note');
  /** The mark in front of a hand's number. */
  const markHtml = r => (!canMark() ? '' : `<button type="button" class="${markClass(r.mark)}" data-act="mark" data-id="${esc(r.hand.id)}" ${isMarked(r.mark) || S.open === r.hand.id ? '' : 'tabindex="-1"'} aria-haspopup="dialog" aria-label="${esc(markLabel(r.mark))}" data-tip="${esc(markWords(r.mark) || 'Add a tag or a note.')}">${markIcon(r.mark)}</button>`);
  /** The note beside the table of the open hand; nothing when there is none. */
  const noteHtml = r => `<button type="button" class="mh-mynote ${r.mark.tag || 'plain'}" data-act="mark" data-id="${esc(r.hand.id)}" aria-haspopup="dialog" ${r.mark.note ? '' : 'hidden'}>${markIcon(r.mark)}<span>${esc(r.mark.note)}</span></button>`;
  // A mark changed: its hand's row, the note of the open hand and the filter
  // button, without drawing the list again.
  function showMark(r) {
    const id = r.hand.id, at = els.main.querySelector(`.mh-row[data-id="${CSS.escape(id)}"] .mh-mk`);
    if (at) {
      at.className = markClass(r.mark);
      at.innerHTML = markIcon(r.mark);
      at.dataset.tip = markWords(r.mark) || 'Add a tag or a note.';
      at.setAttribute('aria-label', markLabel(r.mark));
    }
    const note = S.open === id ? els.main.querySelector('.mh-mynote') : null;
    if (note) note.outerHTML = noteHtml(r);
    if (S.pop !== 'mark' && !!els.main.querySelector('.mh-fb[data-k="mark"]') !== filterShown('mark')) renderFilters();
    placeMark();
  }

  // The box. It hangs on the page, not in the list, so a list drawn again
  // under it (a check that is running) leaves the typing alone.
  let markBox = null;   // { el, id }
  function openMark(id, from) {
    const same = markBox?.id === id;
    closeMark();
    const r = S.rows.find(x => x.hand.id === id);
    if (!r || same) return;
    const el = document.createElement('div');
    el.className = 'mh-markbox';
    el.setAttribute('role', 'dialog');
    el.setAttribute('aria-label', 'Tag and note');
    el.innerHTML = `<div class="tags" role="group" aria-label="Your tag">${TAGS.map(([k, label]) => `<button type="button" class="${k}${r.mark.tag === k ? ' on' : ''}" data-v="${k}" aria-pressed="${r.mark.tag === k}" aria-label="${label}"><i class="mh-dot ${k}"></i></button>`).join('')}</div>` +
      `<textarea rows="2" maxlength="${NOTE_MAX}" aria-label="Your note" placeholder="Your note">${esc(r.mark.note)}</textarea>`;
    document.body.append(el);
    markBox = { el, id };
    const box = el.querySelector('textarea');
    el.addEventListener('click', e => {
      const b = e.target.closest?.('[data-v]');
      if (!b) return;
      const tag = markOf(S.marks[id]).tag === b.dataset.v ? '' : b.dataset.v;
      for (const x of el.querySelectorAll('[data-v]')) { x.classList.toggle('on', x.dataset.v === tag); x.setAttribute('aria-pressed', x.dataset.v === tag); }
      mark(id, { tag });
    });
    box.addEventListener('input', () => mark(id, { note: box.value }, NOTE_WAIT));
    el.addEventListener('focusout', e => { if (e.relatedTarget && !el.contains(e.relatedTarget)) closeMark(); });
    placeMark(from);
    // a phone's keyboard would cover the colors: it comes when the note is tapped
    if (matchMedia('(hover: hover)').matches) { box.focus({ preventScroll: true }); box.setSelectionRange(box.value.length, box.value.length); }
    else el.querySelector('button').focus({ preventScroll: true });
  }
  // under the mark that was clicked, inside the window; over it where the
  // window ends. A hand that is no longer in the list takes its box with it.
  function placeMark(from = null) {
    if (!markBox) return;
    const { el, id } = markBox;
    if (from) markBox.from = from;
    if (!markBox.from?.isConnected || !markBox.from.offsetParent) markBox.from = els.main.querySelector(`.mh-row[data-id="${CSS.escape(id)}"] .mh-mk`);
    const r = markBox.from?.getBoundingClientRect();
    if (!r?.width) return void closeMark();
    const wide = document.documentElement.clientWidth, low = r.bottom + 7;
    const top = low + el.offsetHeight > innerHeight - 8 && r.top - 7 - el.offsetHeight > 60 ? r.top - 7 - el.offsetHeight : low;
    el.style.left = `${Math.max(8, Math.min(r.left - 12, wide - el.offsetWidth - 8)) + scrollX}px`;
    el.style.top = `${top + scrollY}px`;
  }
  function closeMark(focus = false) {
    if (!markBox) return;
    const { el, id } = markBox;
    markBox = null;
    el.remove();
    void sendMarks();
    if (focus) els.main.querySelector(`.mh-row[data-id="${CSS.escape(id)}"] .mh-mk`)?.focus({ preventScroll: true });
  }
  addEventListener('resize', () => placeMark());
  document.addEventListener('pointerdown', e => {
    if (markBox && !markBox.el.contains(e.target) && !e.target.closest?.('[data-act="mark"]')) closeMark();
  }, true);
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && markBox) { e.preventDefault(); e.stopImmediatePropagation(); closeMark(true); }
  });

  function openLive(edit = null) {
    els.main.classList.add('hidden');
    live.open(edit);
    refreshGame();
  }
  const live = initLivePage({
    root: els.live, dayText,
    save: saveTyped,
    sessions: () => S.sessions.filter(s => s.summary?.typed).map(s => ({ name: s.name, title: titleOf(s.name), last: s.summary.last, live: s.summary.live })),
    // what CHECK THIS HAND would run against, or why it cannot run now
    status: hand => {
      const warn = text => ({ ok: false, text, html: `<span class="warn">${esc(text)}</span>` });
      if (S.run) return warn('Other hands are being checked. Save this one and check it when that has ended.');
      if (!S.game) return S.gameWhy ? warn(S.gameWhy) : { ok: false, text: 'Looking at the game in the Preflop Lab…', html: 'Looking at the game in the Preflop Lab…' };
      const fit = hand ? gameFit(hand, S.game.config) : { ok: true };
      if (!fit.ok) return warn(`The Preflop Lab game does not fit this hand: ${fit.why}. Save the hand, open a game that fits there and check it then.`);
      return { ok: true, text: '', html: `Checks against the Preflop Lab game: <b>${esc(S.game.text)}</b>` };
    },
    // back to the session the last hands went into
    close: () => {
      els.main.classList.remove('hidden');
      const name = lastTyped;
      lastTyped = null;
      if (name && name !== S.name && !S.run) select(name); else render();
    },
  });

  /** Every session's document, oldest first: the only place a session's hand
   *  ids are, so each is read once per drop (the open one too: another page
   *  may have changed it); one that cannot be read shuts nothing out. The list
   *  is newest first, and going from the other end names a hand two sessions
   *  share by the older. `unread` gets the names of those that could not be. */
  async function sessionDocs(unread = []) {
    const docs = [];
    for (const s of [...S.sessions].reverse()) {
      const doc = (await api.handsGet(s.name).catch(() => null))?.doc;
      if (doc) docs.push([s.name, doc]); else unread.push(s.name);
    }
    return docs;
  }

  async function remove(name) {
    if (!confirm(`Delete “${titleOf(name)}”?\n\nThe hands, what was checked and your tags and notes are removed from GTOpen.${S.sessions.find(x => x.name === name)?.summary?.typed ? '' : ' Your hand history file is not touched.'}`)) return;
    try {
      for (const [key, u] of unsaved) if (u.name === name) { clearTimeout(u.timer); unsaved.delete(key); }
      await writing;
      await api.handsDelete(name);
      if (S.name === name) await select(null);
      await loadSessions();
    } catch (e) { toast(plain(e), true); }
  }

  // ------------------------------------------------------------- check --

  /** With SHARE SOLVES on: find the Preflop Lab export behind each of these
   *  flops again, so the server can give that situation to the pool on a new
   *  random flop. Only when the game open in the Lab is the session's game.
   *  The export is asked for while the switch is on, which is what lets the
   *  server share it. Returns how many flops were named. */
  async function nameLab(doc, jobs) {
    const sh = await api.share().catch(() => null);
    if (!sh?.on || !sh.hands) return 0;
    const game = await api.pfSession().catch(() => null);
    if (!game || game.state === 'running' || !(game.iteration > 0)) return 0;
    if (!isGameOf(doc.game, gameInfo(game))) return 0;
    const cfg = game.config;
    const io = walker();
    const exportAt = memo(path => api.pfExport(path).catch(() => null));
    const keep = rangeBook(doc.ranges || (doc.ranges = []));
    const hands = new Map(doc.hands.map(h => [h.id, h]));
    let named = 0;
    if (S.run) Object.assign(S.run, { phase: 'pre', done: 0, total: jobs.length });
    for (const [i, job] of jobs.entries()) {
      if (stopAsked) break;
      const hand = hands.get(job.id);
      const w = hand ? await walkPreflop(hand, cfg, io).catch(() => null) : null;
      const exp = w && !w.cut && w.end?.two ? await exportAt(w.path) : null;
      if (exp && exp.range_oop && exp.range_ip && Number.isFinite(exp.pot_bb) && Number.isFinite(exp.eff_stack_bb)) {
        job.lab = { pot_bb: exp.pot_bb, stack_bb: exp.eff_stack_bb, oop: `#${keep(exp.range_oop)}`, ip: `#${keep(exp.range_ip)}` };
        named += 1;
      }
      if (S.run) S.run.done = i + 1;
      if (i % 5 === 4) renderRun();
    }
    return named;
  }

  /** CHECK: every hand before the flop, then the flops ('all'), only the
   *  flops a stopped check left ('rest'), or the hands typed in since the
   *  last check ('new': the others keep theirs, unless the Preflop Lab has
   *  another game open now, which checks every hand against that one). */
  async function check(mode) {
    if (S.run || !S.doc) return;
    const name = S.name;
    stopAsked = false;
    tell('');
    S.run = { name, phase: 'pre', done: 0, total: S.doc.hands.length, same: mode === 'rest' };
    render();
    // with hands added to a checked session, the flops of those hands alone
    let only = null;
    try {
      // the session as it is now: since this page read it, another one may have
      // added hands, or checked it against another game, whose flops are others
      const { doc, results: solved } = await api.handsGet(name);
      let results = solved || {};   // of this session: the user may open another one meanwhile
      if (S.name === name) { S.doc = doc; S.results = results; rebuild(); }
      const fresh = doc.hands.filter(h => !doc.pre?.[h.id]);
      if (mode !== 'rest') {
        const game = await api.pfSession().catch(e => { throw e?.status === 400 ? say('No game is open in the Preflop Lab. Open or solve the game you play there first.') : e; });
        if (game.state === 'running') throw say('The Preflop Lab is solving. Check the hands when it has stopped.');
        if (!(game.iteration > 0)) throw say('The game in the Preflop Lab is not solved yet. Solve it there first.');
        const cfg = game.config, info = gameInfo(game);
        const adds = mode === 'new' && !!doc.pre && isGameOf(doc.game, info);
        const hands = adds ? fresh : doc.hands;
        if (adds) only = new Set(fresh.map(h => h.id));
        S.run.total = hands.length;
        let noEvs = false;
        // an older server has no values per action: the mix is still shown
        const io = walker(path => api.pfActionEvs(path, S.level >= EV_SERVER_LEVEL ? { hands: false } : undefined).catch(e => { if (e?.status === 404 || e?.status === 405) { noEvs = true; return null; } throw e; }));
        const exportAt = memo(path => api.pfExport(path)), exportThree = memo(path => api.pfExport3(path).catch(() => null));
        const old = k => (adds ? doc[k] : null);
        const pre = { ...old('pre') }, skips = { ...old('skips') }, jobs = { ...old('jobs') };
        const ranges = [...(old('ranges') || [])], keep = rangeBook(ranges);
        for (const [i, hand] of hands.entries()) {
          if (stopAsked) throw say('Stopped. Nothing was changed.');
          const w = await walkPreflop(hand, cfg, io);
          pre[hand.id] = { decisions: w.decisions, cut: w.cut, end: w.end };
          // a flop the user was in: a job for the worker, or why there is none
          const setting = { held: w.end?.held, offset: cfg.positions.length - hand.n, game: cfg };
          const exp3 = threeOnFlop(hand, pre[hand.id]) ? await exportThree(w.path) : null;
          const job3 = exp3 && threeJob(hand, exp3, setting);
          if (job3) jobs[hand.id] = bookThree(job3, exp3, keep);
          else if (!w.cut && w.end.kind !== 'folded' && hand.board.length >= 3) {
            let job;
            try {
              const exp = w.end.two ? await exportAt(w.path) : null;
              job = flopJob(hand, exp, setting);
            } catch { job = { skip: 'this flop cannot be built from the game' }; }
            if (job.skip) skips[hand.id] = job.skip;
            else {
              // the ranges once per line; the user's added cards beside the reference
              const exp = await exportAt(w.path);
              const refs = [exp.range_oop, exp.range_ip].map(keep);
              const mine = `${job.combo}:`;
              const add = job.added ? job.spot[job.hero === 0 ? 'range_oop' : 'range_ip'].split(',').filter(p => p.startsWith(mine)).pop() : '';
              if (Number.isFinite(exp.pot_bb) && Number.isFinite(exp.eff_stack_bb)) job.lab = { pot_bb: exp.pot_bb, stack_bb: exp.eff_stack_bb };
              job.spot.range_oop = `#${refs[0]}${job.hero === 0 && add ? `+${add}` : ''}`;
              job.spot.range_ip = `#${refs[1]}${job.hero === 1 && add ? `+${add}` : ''}`;
              jobs[hand.id] = job;
            }
          }
          S.run.done = i + 1;
          if (i % 5 === 4) renderRun();
        }
        // another game opened there meanwhile has answered for some of the hands
        const now = await api.pfSession().catch(e => (e?.status === 400 ? null : game));
        if (!sameGame(game, now)) throw say('The game in the Preflop Lab changed while your hands were checked against it. Nothing was changed here. Check them again.');
        // hands typed in on another device meanwhile stay, and wait for their check
        const { hands: held } = (await api.handsGet(name)).doc;
        Object.assign(doc, { hands: held, game: info, pre, skips, jobs, ranges, noEvs });
        if (!adds) { results = {}; if (S.name === name) S.results = results; }
        rebuild();
        doc.summary = summaryOf(doc, rowsOf(doc, results, false, three()));
        await api.handsSave(name, doc, !adds);
      }
      if (mode === 'rest' && three() === 'on') {
        const lacks = rowsOf(doc, results, false, 'on').filter(r => r.of3 && !r.job).map(r => r.hand);
        if (lacks.length) {
          // (without them the flops of two players still go on)
          try { await addThree(name, doc, lacks); }
          catch (e) { if (!summaryOf(doc, rowsOf(doc, results, false, 'off')).waiting) throw e; told(name, plain(e)); }
          if (stopAsked) throw say('Stopped. Nothing was changed.');
        }
      }
      // not solved yet, or left out as too big for the card the last time
      const todo = Object.values(doc.jobs || {}).filter(j => (!results[j.id] || results[j.id].left) && (!only || only.has(j.id)) && (!j.three || three() === 'on'));
      if (!todo.length) { S.run = null; await finish(name); return; }
      // the server takes 5,000 flops a run; CHECK THE REST goes on with the others
      const now = todo.slice(0, 5000);
      // a session checked before SHARE SOLVES was on names no Lab export yet
      const unnamed = now.filter(j => !j.lab && !j.three);
      if (namesLab() && unnamed.length) {
        const named = await nameLab(doc, unnamed).catch(() => 0);
        if (stopAsked) throw say('Stopped. Nothing was changed.');
        // (that took a while: hands that came in meanwhile are kept here too)
        if (named) await api.handsGet(name).then(now => api.handsSave(name, Object.assign(doc, { hands: now.doc.hands }))).catch(() => {});
      }
      // the page shows what the check has: after a look at another session it has read a copy of its own
      if (S.name === name) { S.doc = doc; S.results = results; }
      await api.handsRun(name, now.map(j => unpackJob(j, doc.ranges || [], namesLab())),
        canChoose() ? { order: S.opts.order, gpu_only: gpuOnly() } : {});
      S.run = { name, phase: 'flop', done: 0, total: now.length, seconds: 0, seen: 0, since: Date.now(), ids: new Set(now.map(j => j.id)) };
      rebuild(); render(); renderSide();
      poll();
    } catch (e) {
      S.run = null;
      if (isGone(e) && S.name === name) return void await select(name);
      told(name, plain(e));
      rebuild(); render(); renderSide();
    }
  }

  /** The jobs of these hands' flops of three, for a session checked before
   *  GTOpen solved them: each hand is walked down the game again for its
   *  three ranges, so the game open now has to be the session's. */
  async function addThree(name, doc, hands) {
    const game = await api.pfSession().catch(() => null);
    if (game?.state === 'running') throw say('The Preflop Lab is solving. A flop with three players can be checked when it has stopped.');
    if (!game || !isGameOf(doc.game, gameInfo(game))) {
      throw say(`Flops with three players need the ranges of the game this session was checked against: ${doc.game?.text || 'another one'}. Open it in the Preflop Lab and try again, or press CHECK AGAIN to check every hand against the game that is open now.`);
    }
    const cfg = game.config, io = walker(), exportThree = memo(path => api.pfExport3(path));
    const keep = rangeBook(doc.ranges || (doc.ranges = [])), jobs = {};
    for (const hand of hands) {
      if (stopAsked) return;
      const w = await walkPreflop(hand, cfg, io);
      if (w.cut || !w.end?.three) continue;
      const exp = await exportThree(w.path), job = threeJob(hand, exp, { held: w.end.held, offset: cfg.positions.length - hand.n, game: cfg });
      if (job) jobs[hand.id] = bookThree(job, exp, keep);
    }
    if (!Object.keys(jobs).length) throw say('This flop cannot be built from the game that is open in the Preflop Lab.');
    doc.jobs = { ...doc.jobs, ...jobs };
    for (const id of Object.keys(jobs)) if (doc.skips) delete doc.skips[id];
    // (hands that came in meanwhile are kept)
    const { hands: held } = (await api.handsGet(name)).doc;
    await api.handsSave(name, Object.assign(doc, { hands: held }), false);
  }

  /** One hand's flop, alone. CHECK THIS FLOP under a hand whose flop three
   *  players saw; and WHY for one that was checked before the check kept it:
   *  its flop is solved again, and the result takes the old one's place. If
   *  that fails the old one stays and the hand says so (refreshNote). It is
   *  not offered to SHARE SOLVES a second time (no Lab export named).
   *  `answer`: CHECK IT ANYWAY, also for a hand that has its answer: the new
   *  result would be without. */
  async function solveOne(id, answer = false) {
    if (S.run || !S.rows.some(r => r.hand.id === id && (r.job || r.of3))) return;
    const name = S.name;
    stopAsked = false;
    tell('');
    S.run = { name, phase: 'flop', done: 0, total: 1, seconds: 0, seen: 0, since: Date.now(), one: id, ids: new Set([id]), same: true };
    try {
      // (as in `check`: the flop of the check the session has now)
      const { doc, results } = await api.handsGet(name), hand = doc.hands.find(h => h.id === id);
      if (S.name === name) { S.doc = doc; S.results = results || {}; }
      if (hand && !doc.jobs?.[id] && threeOnFlop(hand, doc.pre?.[id])) await addThree(name, doc, [hand]);
      const job = doc.jobs?.[id];
      if (!job || stopAsked) { S.run = null; return void await finish(name); }
      const asked = answer || results?.[id]?.cut?.answer ? { answer: true } : {};
      await api.handsRun(name, [{ ...unpackJob(job, doc.ranges || [], false), ...asked }], canChoose() ? { order: 'file', gpu_only: gpuOnly() } : {});
      rebuild(); render(); renderSide();
      poll();
    } catch (e) {
      S.run = null;
      if (isGone(e) && S.name === name) return void await select(name);
      told(name, plain(e), id);
      rebuild(); render();
    }
  }

  let pollTimer = null;
  function poll() {
    clearTimeout(pollTimer);
    pollTimer = setTimeout(async () => {
      const run = S.run;
      if (!run || run.phase !== 'flop') return;
      let st;
      try { st = await api.handsStatus(); } catch { poll(); return; }
      if (st.running && st.name === run.name) {
        Object.assign(run, flopBits(run, st), { done: st.done, total: st.total, seconds: st.seconds, hand: st.hand, ...runBits(st) });
        if (run.sizing) run.seen = 0;
        run.marks = run.sizing ? [] : notePace(run.marks, st.done - run.left, st.seconds);
        // the list fills in while the flops are solved (the worker saves every few hands)
        if (S.name === run.name && !run.sizing && st.done >= run.seen + 4) {
          run.seen = st.done;
          try {
            const asked = performance.now(), got = await api.handsGet(run.name, true);
            // (the user may have gone to another session while they were on their way)
            if (S.name === run.name) { S.results = got.results || {}; if (canMark()) takeMarks(got.notes, asked); rebuild(); renderList(); }
          } catch { /* next round */ }
        }
        renderRun();
        poll();
        return;
      }
      S.run = null;
      if (st.error && st.name === run.name) told(run.name, st.error, run.one);
      await finish(run.name);
    }, 1500);
  }

  // A check that is running and that this page did not start (the page was
  // refreshed, another window started it, or a second GTOpen program on this
  // PC did: the server tells of that one too): follow it.
  // what the server says beyond the count: sizing the flops up first, flops
  // left out so far, the share of the work done
  const runBits = st => ({ sizing: st.phase === 'sizing', left: st.left || 0, work: st.work || 0 });
  function attach(st) {
    S.run = { name: st.name, phase: 'flop', done: st.done, total: st.total, seconds: st.seconds, hand: st.hand, seen: st.done, since: Date.now(), ...runBits(st), ...flopBits(null, st) };
    if (S.run.sizing) S.run.seen = 0;
    poll();
  }
  // Every few seconds, on any tab: is a check running that the page does not
  // know of? The top bar says so wherever the user is.
  let watching = null;
  function watch(soon = false) {
    clearTimeout(watching);
    watching = setTimeout(async () => {
      if (!S.run && !S.old) {
        try {
          const st = await api.handsStatus();
          if (st.running && !S.run) { attach(st); if (started) { rebuild(); render(); renderSide(); } }
        } catch (e) { if (e?.status === 404 || e?.status === 405) return; }
      }
      watch();
    }, soon ? 300 : 5000);
  }

  // A check ended (or was stopped): read what it left and keep the summary.
  // The session is read again before anything is written back: a check this
  // page only followed may have been started from a newer copy of it (CHECK
  // AGAIN in another window), and a hand may have been typed in on the phone
  // while this page's own check ran.
  async function finish(name) {
    try {
      const asked = performance.now(), got = await api.handsGet(name);
      got.results = got.results || {};
      const rows = rowsOf(got.doc, got.results, false, three());
      got.doc.summary = summaryOf(got.doc, rows);
      await api.handsSave(name, got.doc, false);
      if (S.name === name) { S.doc = got.doc; S.results = got.results; takeMarks(got.notes, asked); S.rows = withMarks(rows); S.counts = null; }
    } catch (e) { if (S.name === name) tell(plain(e)); }
    await loadSessions();
    render();
  }

  async function stop() {
    stopAsked = true;
    if (S.run?.phase === 'flop') { try { await api.handsStop(); } catch { /* the poll says what happened */ } }
    if (S.run) { S.run.stopping = true; renderRun(); }
  }

  // ------------------------------------------------------------- draw --

  function renderSide() {
    els.addNote.textContent = S.addNote || '';
    els.addNote.classList.toggle('hidden', !S.addNote);
    els.count.textContent = S.sessions.length ? String(S.sessions.length) : '';
    if (S.old) { els.sessions.innerHTML = `<div class="mh-none">My Hands needs the newer GTOpen program: close GTOpen, start it again, then refresh this page.</div>`; return; }
    els.sessions.innerHTML = S.sessions.map(s => {
      const m = s.summary || {};
      // the open session's flops still to solve go by the choice as it is now
      const waiting = s.name === S.name && S.doc ? S.rows.filter(r => r.waits).length : m.waiting;
      const busy = S.run?.name === s.name;
      const line = busy ? `<span class="mh-live"></span>${esc(busyText(S.run).replace('checking hands · ', 'checking · '))}`
        : esc(!m.checked ? 'not checked yet'
          : `${num(m.per100)} bb per 100 lost${waiting ? ` · ${waiting} flop${waiting === 1 ? '' : 's'} to solve` : ''}`);
      return `<div class="mh-lib${s.name === S.name ? ' on' : ''}" data-name="${esc(s.name)}" role="button" tabindex="0">` +
        `<b>${esc(titleOf(s.name))}</b>${many(m.hands ?? 0)} ${m.hands === 1 ? 'hand' : 'hands'}${m.typed ? ' typed in' : ''}<br>${line}` +
        `<button type="button" class="mh-del" data-del="${esc(s.name)}" aria-label="Delete ${esc(titleOf(s.name))}" data-tip="Delete this session.">✕</button></div>`;
    }).join('') || `<div class="mh-none">No hands yet.</div>`;
  }

  const sortKey = {
    n: r => r.n,
    date: r => dateKey(r.hand.date),
    seat: r => r.hand.hero - r.hand.n,
    street: r => (r.worst ? ['pre', 0, 1, 2].indexOf(r.worst.street) : 9),
    net: r => r.net ?? 0,
    lost: r => r.lost,
  };
  // The hands the filters leave, and (in the list) the hands of the leak
  // that was clicked.
  function passing() {
    const on = anyOn(S.filter), leak = S.view === 'hands' ? S.leak : null;
    let rows = on ? S.rows.filter(r => keeps(S.filter, r)) : [...S.rows];
    if (leak) rows = rows.filter(r => leak.ids.has(r.hand.id));
    // what is left, for the line beside the filters
    S.kept = on || leak ? { n: rows.length, lost: rows.reduce((x, r) => x + r.lost, 0) } : null;
    return rows;
  }
  function sorted() {
    const { key, dir } = S.sort;
    const f = sortKey[key];
    return passing().sort((a, b) => {
      // hands with nothing checked stay at the bottom, except in the file's
      // own order and by date, where every hand keeps its place; by result
      // it is the hands with no result that do, checked or not
      if (key === 'net') { if ((a.net == null) !== (b.net == null)) return a.net == null ? 1 : -1; }
      else if (key !== 'n' && key !== 'date' && a.any !== b.any) return a.any ? -1 : 1;
      return (f(a) - f(b)) * dir || b.lost - a.lost || a.n - b.n;
    });
  }

  function solveCell(r, e) {
    if (!e.d) return `<span class="dim" ${r.why ? `data-tip="${esc(r.why)}"` : ''}>not checked</span>`;
    return `<span class="mh-solve" ${decisionTip(r.hand, e)}>${barHtml(e.d)}<span class="mh-bar-t">${esc(solveWords(e.d))}</span></span>`;
  }
  const lostCell = d => (d && Number.isFinite(d.loss) ? `<span class="${lossClass(counted(d))}">${d.rough && counted(d) ? '~' : ''}${bbText(counted(d))}</span>` : '');

  // ------------------------------------------------------------ replay --

  // The frame the open hand's replay shows: the one asked for, else the
  // deal, so every hand plays back from its beginning (NEXT MISTAKE jumps on).
  function replayAt(r, frames) {
    return Number.isInteger(S.step) ? Math.max(0, Math.min(frames.length - 1, S.step)) : 0;
  }

  // The table (hand_table.js). It is 300 px tall (app.css) so the arrows
  // under it end about level with ODDS beside it.
  function tableOf(r, f, gone) {
    return tableHtml({ hand: r.hand, frame: f, gone, shape: phone.matches ? 'tall' : 'wide', verdict: f.mine >= 0 ? verdictOf(r.entries[f.mine]) : '' });
  }

  // A step in two parts. `say` goes beside the table: the step in words and,
  // at the user's decision, the verdict, the solve's mix and ODDS (the pot
  // odds, the equity, EQR and MDF of a bet the user faces, and how often a
  // bluff has to get a fold; oddsOf). `under` goes under the two, across the
  // whole width: WHY, the user's action against the other choices at the
  // decision as Browse's WHY says it, one block each, side by side. Where
  // their action lost chips the solve's best action comes first (decisionWhys).
  function replayPanel(r, f) {
    const h = r.hand;
    if (f.end) return { say: panel.end(h, f), under: '' };
    const e = f.mine >= 0 ? r.entries[f.mine] : null;
    const what = `${esc(stepWords(h, f))}${f.deal && f.board.length ? ` ${cards(f.board.slice(f.street === 0 ? 0 : -1))}` : ''}`;
    // the verdict sits on the line of the action it is about
    const head = v => `<div class="k">${STREET_NAME[f.street].toUpperCase()}</div><div class="wv"><span class="w">${what}</span>${v || ''}</div>`;
    const note = n => (n ? `<div class="dim sm-note">${esc(n)}</div>` : '');
    if (!e) return { say: head() + note(f.deal && f.street === 'pre' ? 'Step through the hand with the arrows. The bigger dots are your decisions: green as the solve, yellow a small loss, red a mistake.' : ''), under: '' };
    if (!e.d) {
      // a bet faced has a price whether the decision was solved or not: the
      // sums that need no solve (bareOdds)
      const odds = bareOdds(h, f.mine, e, spotOf(r.job));
      const add = r.job && S.level >= CUT_EQ_LEVEL && lacksCutEq(h, f.mine, e);
      return {
        say: head(`<span class="v none">NOT CHECKED</span>`) + (odds ? panel.money(h, e) : '') + note(r.why || 'The check has not reached this decision.') +
          (odds ? panel.odds(odds, h) : '') + note(add ? 'ODDS: your equity against this bet was not kept when this hand was checked. Press ODDS under the hand to add it.' : '') +
          answerPart(r, e, f.mine),
        under: '',
      };
    }
    return panel.decision(h, f, e, { what, spot: spotOf(r.job) });
  }

  // Under a reply the check left out because the solve hardly makes the bet
  // before it: what it should be against two kinds of player, or the button
  // that works it out (hand_answer.js).
  function answerPart(r, e, k) {
    if (!canAnswer(e)) return '';
    const who = r.hand.seats[moneyAt(r.hand, k)?.who]?.pos || 'the other player', failed = e.cut.answer?.failed;
    const block = panel.answer(e.cut, who);
    if (block || !r.job || S.level < ANSWER_LEVEL) return block;
    const mine = S.run?.one === r.hand.id;
    return `<div class="mh-ask"><span ${S.run && !mine ? 'data-tip="Hands are being checked. This can be worked out when that ends."' : ''}>` +
      `<button type="button" class="btn primary sm" data-act="answer" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
      `data-tip="Works out what to do here against two kinds of player: one who makes this play with a mix of strong hands and bluffs, and one who makes it with strong hands only. It solves the hand’s flop again and then each of the two, so it takes a few times as long as one hand of a check.">` +
      `${mine ? 'WORKING IT OUT…' : 'CHECK IT ANYWAY'}</button></span>` +
      (failed && !mine ? `<div class="dim sm-note">It could not be worked out: ${esc(failed)}</div>` : '') + `</div>`;
  }

  // a street's name in the arrows line, in the parts a narrow column drops:
  // `.c` first (PREFLOP to PRE, RESULT to END), then `.b` (down to P F T R)
  const STRIP_NAME = {
    pre: '<span class="k">P<span class="b">RE</span><span class="c">FLOP</span></span>',
    0: '<span class="k">F<span class="b">LOP</span></span>',
    1: '<span class="k">T<span class="b">URN</span></span>',
    2: '<span class="k">R<span class="b">IVER</span></span>',
    end: '<span class="k b"><span class="c">RESULT</span><span class="s">END</span></span>',
  };

  // Right under the table, in its column: the arrows and one dot per step,
  // street by street. Nothing above it changes height, so it never moves.
  function replayStrip(r, frames, at) {
    const h = r.hand;
    const groups = [];
    frames.forEach((f, i) => {
      const group = f.end ? 'end' : f.street;
      if (!groups.length || groups.at(-1).street !== group) groups.push({ street: group, dots: [] });
      const e = f.mine >= 0 ? r.entries[f.mine] : null;
      const cls = ['dot', f.mine >= 0 ? 'me' : '', f.mine >= 0 ? verdictOf(e) || 'none' : '', f.deal ? 'deal' : '', f.end ? 'end' : '', i === at ? 'on' : ''].filter(Boolean).join(' ');
      groups.at(-1).dots.push(`<button type="button" class="${cls}" data-act="step" data-to="${i}" data-tip="${esc(stepWords(h, f))}" aria-label="${esc(stepWords(h, f))}"></button>`);
    });
    const next = frames.findIndex((f, i) => i > at && f.mine >= 0 && ['sm', 'bg'].includes(verdictOf(r.entries[f.mine])));
    return `<div class="mh-strip">` +
      `<button type="button" class="btn sm" data-act="step" data-to="${at - 1}" ${at <= 0 ? 'disabled' : ''} data-tip="One step back (left arrow key)" aria-label="One step back">◀</button>` +
      `<button type="button" class="btn sm" data-act="step" data-to="${at + 1}" ${at >= frames.length - 1 ? 'disabled' : ''} data-tip="One step on (right arrow key)" aria-label="One step on">▶</button>` +
      `<button type="button" class="btn sm" data-act="step" data-to="${next}" ${next < 0 ? 'disabled' : ''} data-tip="Jumps to your next decision that lost something.">NEXT MISTAKE</button>` +
      // always one line: a column too narrow for the whole names shows the
      // short ones (PRE, END), a narrower one the first letters (app.css)
      `<span class="grps">` +
      groups.map(g => `<span class="grp">${STRIP_NAME[g.street]}<span class="dots">${g.dots.join('')}</span></span>`).join('') +
      `</span></div>`;
  }

  function replayHtml(r) {
    const frames = replayFrames(r.hand);
    const at = replayAt(r, frames);
    const f = frames[at];
    // a session read in before the ending was kept: say at the last step how to get it
    const more = !r.hand.end && at === frames.length - 1
      ? `<div class="dim sm-note">${esc(noEnd(r.hand))}</div>` : '';
    // Only this step's words and blocks are there: the arrows are over them,
    // under the table, so nothing has to keep room for the longer steps, and
    // the table of streets comes right under what the step shows.
    const p = replayPanel(r, f);
    return `<div class="mh-replay" data-at="${at}" data-frames="${frames.length}">` +
      `<div class="top"><div class="mh-left">${tableOf(r, f, uncalled(frames, at))}${replayStrip(r, frames, at)}</div>` +
      `<div class="mh-say">${noteHtml(r)}${p.say}${more}</div>${p.under ? `<div class="mh-under">${p.under}</div>` : ''}</div></div>`;
  }

  // Draws the open hand again in its place. A step with less on it makes the
  // page shorter; when the page was scrolled down further than it is now
  // long, the browser would slide everything down and the arrows would move
  // under the pointer. So the page keeps that much empty room at its very
  // end (never inside the hand), and gives it back as soon as it can.
  const room = { px: 0, id: null };
  function setRoom(px) {
    room.px = Math.max(0, px);
    els.main.style.marginBottom = room.px >= 1 ? `${Math.round(room.px)}px` : '';
  }
  function drawOpen(r, cell) {
    const top = () => cell.querySelector('.mh-strip')?.getBoundingClientRect().top;
    const before = top();
    cell.innerHTML = openInner(r);
    const moved = top() - before, page = document.scrollingElement;
    if (!Number.isFinite(moved) || !page) return;
    if (moved > 0.5) {
      room.id = S.open;
      setRoom(room.px + moved);
      page.scrollTop += moved;
    } else if (room.px) setRoom(room.px - Math.max(0, page.scrollHeight - page.clientHeight - page.scrollTop));
  }

  // Step the open hand's replay without drawing the whole list again.
  function stepTo(to) {
    const r = S.rows.find(x => x.hand.id === S.open);
    const cell = els.main.querySelector('.mh-openrow > td');
    if (!r || !cell || !Number.isInteger(to) || to < 0) return;
    S.step = Math.min(to, replayFrames(r.hand).length - 1);
    const focus = document.activeElement?.closest?.('.mh-strip') ? document.activeElement.dataset.to : null;
    drawOpen(r, cell);
    if (focus != null) (cell.querySelector(`.mh-strip .dot.on`) || cell.querySelector('.mh-strip .btn:not([disabled])'))?.focus();
  }

  // Fold or open the ODDS block or the WHY blocks of the open hand, and keep it so.
  function foldBlock(kind) {
    if (!(kind in S.fold)) return;
    S.fold[kind] = !S.fold[kind];
    keepFold();
    const r = S.rows.find(x => x.hand.id === S.open);
    const cell = els.main.querySelector('.mh-openrow > td');
    if (!r || !cell) return;
    drawOpen(r, cell);
    cell.querySelector(`${kind === 'odds' || kind === 'answer' ? '.mh-say' : '.mh-under'} [data-act="fold"][data-v="${kind}"]`)?.focus();
  }

  function openHtml(r) { return `<tr class="mh-openrow"><td colspan="10">${openInner(r)}</td></tr>`; }
  function openInner(r) {
    const h = r.hand;
    const frames = replayFrames(h);
    const now = frames[replayAt(r, frames)].mine;
    const lines = r.entries.map((e, k) => {
      const street = e.first ? STREET_NAME[e.street].toUpperCase() : '';
      const what = [
        e.first && e.cards.length ? `<span class="nw">${cards(e.cards)} <span class="dim">pot ${num(e.pot)}</span></span>` : '',
        esc(e.before),
      ].filter(Boolean).join(e.before ? ' · ' : '');
      const bad = r.worst === e;
      return `<div class="st${bad ? ' bad' : ''}${k === now ? ' now' : ''}" data-act="step" data-to="${frameOfMine(frames, k)}"><span class="n">${street}</span><span class="a">${what || '<span class="dim">first to act</span>'}</span>` +
        `${youHtml(e, 'y')}<span>${solveCell(r, e)}</span><span class="l">${lostCell(e.d)}</span></div>`;
    }).join('');
    const post = r.flop?.ok ? r.entries.filter(e => e.d && e.street !== 'pre') : [];
    const at = post.length ? (r.worst && r.worst.street !== 'pre' ? r.worst : post[post.length - 1]) : null;
    // how far the table is from the game matters only to a hand that was checked
    const table = r.score?.tag === 'not checked' ? [] : gameNotes(h, S.doc.game, r.of3 && !!r.flop?.ok).map(n => (n.startsWith('played') ? `this hand was ${n}` : n));
    // not while it is being tried again
    const failed = S.run?.one === h.id ? null : refreshNote(r.flop);
    const notes = [r.why, ...table].filter(Boolean).map(n => `${n[0].toUpperCase()}${n.slice(1)}${/[.!?]$/.test(n) ? '' : '.'}`);
    return `<div class="mh-open">${h.cards.length === 2 ? replayHtml(r) : ''}` +
      `<div class="hd"><span>STREET</span><span>WHAT HAPPENED</span><span>YOU</span><span>THE SOLVE WITH YOUR HAND</span><span class="r">LOST, BB</span></div>` +
      (lines || `<div class="st"><span class="n"></span><span class="a dim">You had no decision in this hand.</span></div>`) +
      `<div class="ft">${at ? `<button type="button" class="btn primary sm" data-act="browse" data-id="${esc(h.id)}" data-tip="Builds this hand’s flop in Setup, solves it again and opens Browse at your ${STREET_NAME[at.street].toLowerCase()} decision with your hand picked. Bet sizing gets the sizes the hand was played with and common sizes beside them, as many as your machine has room for. It replaces the spot that is open in Browse.">OPEN IN BROWSE</button>` : ''}` +
      threeButton(r) + whyButton(r, post) + (h.typed ? `<button type="button" class="btn sm" data-act="tedit" data-id="${esc(h.id)}" ${S.run ? 'disabled' : ''} data-tip="Opens the hand as you typed it in, to change any part of it. It is then checked again.">CHANGE THIS HAND</button>` +
        `<button type="button" class="btn sm" data-act="tdel" data-id="${esc(h.id)}" ${S.run ? 'disabled' : ''} data-tip="Takes this hand out of the session.">DELETE</button>` : '') + `<span>${notes.map(esc).join(' ')}</span></div>` +
      (S.note && S.noteFor === h.id ? `<div class="mh-note" role="alert">${esc(S.note)}</div>` : '') +
      (failed ? `<div class="mh-note" role="status">${esc(failed.text)} <button type="button" class="info-dot" aria-label="Why it failed" data-tip="${esc(failed.tip)}">?</button></div>` : '') + `</div>`;
  }

  // A hand whose flop three players saw and nothing has solved: the button
  // that solves it alone, whatever the check does with such flops.
  function threeButton(r) {
    if (!r.of3 || r.flop?.ok || !three()) return '';
    const mine = S.run?.one === r.hand.id;
    return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. This flop can be checked when that ends."' : ''}>` +
      `<button type="button" class="btn primary sm" data-act="flop3" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
      `data-tip="Solves this hand’s flop for its three players, this one alone, and grades your decisions after it.">${mine ? 'CHECKING THIS FLOP…' : 'CHECK THIS FLOP'}</button></span>`;
  }

  // A hand checked before the check kept WHY for every choice: a button that
  // solves its flop again, this hand alone, so its decisions get their WHY.
  // The same button brings a hand checked before the check kept the equity
  // and the other player's folds, or what chips are worth in a tournament or a
  // side game, its ODDS (it reads ODDS when only they lack).
  function whyButton(r, post) {
    const why = post.some(e => lacksWhy(e.d) && S.level >= whyLevel(e.d));
    const spot = spotOf(r.job), lacking = post.filter(e => lacksOdds(e.d, spot) && S.level >= oddsLevel(e.d));
    const odds = lacking.length > 0;
    // all that is missing is what the prizes or the side game make of the sums
    const prices = odds && lacking.every(e => 'eq' in e.d);
    // its WHY was split by older rules: checking it again puts its lines right
    const words = !why && S.level >= RULES_LEVEL && post.some(e => oldRules(e.d));
    const who = S.level >= WHO_LEVEL && post.some(e => lacksWho(e.d));
    // the check ended at a bet the solve hardly makes, before the equity
    // against it was kept
    const cut = S.level >= CUT_EQ_LEVEL && !!r.flop?.ok && r.entries.some((e, k) => lacksCutEq(r.hand, k, e));
    // a river it checked before the check compared bet sizes
    const sizes = S.level >= SIZES_LEVEL && post.some(e => lacksSizes(e.d));
    if (!r.job || !(why || odds || words || who || cut || sizes)) return '';
    const mine = S.run?.one === r.hand.id;
    const equity = spot?.seven_deuce ? 'your equity' : 'your equity and EQR';
    if (words) {
      const tip = 'WHY has better rules since this hand was checked: each line now says how the money comes about, and only names hands it is true of. This solves the hand’s flop again, which takes as long as one flop of a check, and works WHY out again.';
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. WHY for this hand can be worked out again when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} data-tip="${tip}">` +
        `${mine ? 'WORKING OUT WHY…' : 'WHY'}</button></span>`;
    }
    if (!why && !odds && !cut && !who) {
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. The river’s bet sizes can be compared when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
        `data-tip="This hand was checked before GTOpen compared bet sizes on the river. This solves its flop again, which takes as long as one flop of a check, and adds SIZES to your river decision: what every size would have earned with your cards, what the other player folds against it, and which of your hands like which size.">` +
        `${mine ? 'COMPARING THE SIZES…' : 'SIZES'}</button></span>`;
    }
    if (!why && !odds && !cut) {
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. This can be worked out when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
        `data-tip="This hand was checked before GTOpen kept which hands each line of WHY means. This solves its flop again, which takes as long as one flop of a check. After that, pointing at a WHY line shows a chart of the other player’s hands it is about, with how much of their range they are.">` +
        `${mine ? 'WORKING IT OUT…' : 'WHICH HANDS'}</button></span>`;
    }
    if (!why) {
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. This hand’s odds can be worked out when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
        `data-tip="${prices ? `This hand was checked before ODDS counted ${evMode(spot).adds}. This solves its flop again, which takes as long as one flop of a check, and adds how often a call and a bluff have to win with ${evMode(spot).adds}, and your EQR.`
          : odds ? 'This hand was checked before GTOpen kept your equity at each decision. This solves its flop again, which takes as long as one flop of a check, and adds ' + equity + ' beside the pot odds, and how often the other player folds to a bluff.'
          : 'This hand was checked before GTOpen kept your equity against a bet the solve hardly makes. This solves its flop again, which takes as long as one flop of a check, and adds your equity beside the pot odds of that bet.'}">` +
        `${mine ? 'WORKING OUT THE ODDS…' : 'ODDS'}</button></span>`;
    }
    return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. WHY for this hand can be worked out when that ends."' : ''}>` +
      `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
      `data-tip="This hand was checked before GTOpen kept WHY for every choice. This solves its flop again, which takes as long as one flop of a check, and adds WHY to your decisions after the flop: your action compared with each other choice, folds too, and why the solve’s best action beats yours where you lost chips.${prices ? ` It also counts ${evMode(spot).adds} in ODDS.` : odds ? ` It also adds ${equity} to ODDS.` : ''}">` +
      `${mine ? 'WORKING OUT WHY…' : 'WHY'}</button></span>`;
  }

  function rowHtml(r) {
    const h = r.hand, w = r.worst;
    const board = h.board.length ? ` <span class="nw">${cards(h.board.slice(0, 3))}${h.board[3] ? ' ' + card(h.board[3]) : ''}${h.board[4] ? ' ' + card(h.board[4]) : ''}</span>` : '';
    const tag = r.tag ? ` <span class="mh-tag" ${r.why ? `data-tip="${esc(r.why)}"` : ''}>${esc(r.tag)}</span>` : '';
    const you = w ? youHtml(w) : r.any ? '<span class="dim">All as the solve</span>' : '';
    const lost = r.any ? `<span class="${lossClass(r.lost)}">${bbText(r.lost)}</span>` : '<span class="dim">—</span>';
    // what the hand did to their stack: plain ink, as in the replay (green
    // and red are for decisions against the solve)
    const net = r.net == null
      ? `<span class="dim" data-tip="${esc(h.end ? 'The file does not say who took this pot.' : noEnd(h))}">—</span>`
      : Math.abs(r.net) < 0.05 ? '<span class="dim">0.0</span>' : netText(r.net);
    // where the hand sits in the file, and when it was played
    const no = `Hand ${many(r.n + 1)} of ${many(S.rows.length)}, in the order ${h.typed ? 'you typed them in' : 'of your file'}.${h.id && !h.typed ? ` The site’s number for it is ${siteNumber(h.id)}.` : ''}`;
    const day = dayText(h.date);
    return `<tr class="mh-row${S.open === h.id ? ' sel' : ''}${r.any ? '' : ' off'}" data-id="${esc(h.id)}" tabindex="0">` +
      `<td class="no" data-tip="${esc(no)}">${markHtml(r)}<span>${many(r.n + 1)}</span></td>` +
      `<td class="day" ${day ? `data-tip="${esc(h.typed ? `Typed in ${whenText(h.date)}.` : `${whenText(h.date)}, as the file has it.`)}"` : ''}>${day ? esc(day) : '<span class="dim">—</span>'}</td>` +
      `<td>${h.cards.length === 2 ? cards(h.cards) : '<span class="dim">—</span>'}</td><td class="seat">${esc(h.seats[h.hero]?.pos || '')}</td>` +
      `<td class="w">${esc(preWords(h))}.${board}${tag}</td><td class="net">${net}</td><td>${w ? STREET_NAME[w.street] : ''}</td><td>${you}</td>` +
      `<td>${w ? solveCell(r, w) : ''}</td><td class="lost">${lost}</td></tr>` + (S.open === h.id ? openHtml(r) : '');
  }

  function listHtml() {
    const rows = sorted();
    if (!rows.length && S.kept) return `<div class="mh-none">No hand passes these filters. <button type="button" class="btn sm" data-act="fclear">CLEAR THE FILTERS</button></div>`;
    const shown = S.all ? rows : rows.slice(0, ROWS_SHOWN);
    const th = (key, label, cls = '', tip = 'Sort by this column.') => {
      const on = S.sort.key === key;
      return `<th class="${cls}${on ? ' s' : ''}"><button type="button" data-sort="${key}" data-tip="${esc(`${tip} Click again to turn the order round.`)}">${label}${on ? (S.sort.dir < 0 ? ' ▾' : ' ▴') : ''}</button></th>`;
    };
    return `<table class="mh-list${canMark() ? ' marks' : ''}"><thead><tr>${th('n', '#', 'r')}${th('date', 'DATE')}<th>HAND</th>${th('seat', 'SEAT')}<th>THE SPOT</th>${th('net', 'RESULT, BB', 'r net', NET_TIP)}${th('street', 'WORST DECISION')}<th>YOU</th>` +
      `<th>THE SOLVE <button type="button" class="info-dot" aria-label="What the solve column shows" data-tip="What the solve does with your exact cards at your costliest decision of the hand. Point at a bar for every action: how often the solve takes it and what it gives up.">?</button></th>${th('lost', 'LOST, BB', 'r')}</tr></thead>` +
      `<tbody>${shown.map(rowHtml).join('')}</tbody></table>` +
      (rows.length > shown.length ? `<button type="button" class="btn sm mh-more" data-act="all">SHOW ALL ${rows.length} HANDS</button>` : '');
  }
  // ------------------------------------------------------------- leaks --

  // One track from 0 to 100%: a tick where the solve is, a dot where the
  // user is, and the gap between them drawn when it is worth a look.
  function trackHtml(you, solve) {
    if (you == null || solve == null) return '';
    const gap = Math.abs(you - solve), at = x => `${Math.round(Math.max(0, Math.min(1, x)) * 1000) / 10}%`;
    const bar = gap >= GAP_SHOWN ? `<i class="gap${gap >= GAP_BIG ? ' big' : ''}" style="left:${at(Math.min(you, solve))};width:${at(gap)}"></i>` : '';
    return `<span class="mh-trk">${bar}<i class="sv" style="left:${at(solve)}"></i><i class="me" style="left:${at(you)}"></i></span>`;
  }
  const TRACK_KEY = `<span class="mh-key"><i class="me"></i>you</span><span class="mh-key"><i class="sv"></i>the solve</span>`;
  const LEAK_TIPS = {
    times: 'How often you were in this spot and could have taken the action.',
    you: 'How often you took the action there.',
    solve: 'How often the solve takes it there with the very cards you were dealt. Both numbers count only the times the solve holds your cards there too.',
    mistakes: 'How often it was a mistake: it gave up 0.05 bb or more, and the solve does not do it with your cards.',
    lost: 'What those mistakes gave up against the solve, in all.',
    per100: 'This leak’s loss for every 100 hands checked.',
  };
  const SOLVE_TH = `<th class="r">THE SOLVE <button type="button" class="info-dot" aria-label="What the solve's number is" data-tip="${esc(LEAK_TIPS.solve)}">?</button></th>`;
  // the words at the end of a row that opens its hands
  const goCell = hands => `<td class="go">${hands ? `<b>SEE THE ${hands === 1 ? 'HAND' : `${many(hands)} HANDS`} </b>▸` : ''}</td>`;
  const noneHtml = (hands, head = '') => {
    const why = !hands ? (S.kept ? 'No checked hand passes these filters.' : 'No hand is checked yet.') : `No mistakes in ${hands === 1 ? 'this hand' : `these ${many(hands)} hands`}.`;
    return `${head}<div class="mh-none">${why}${S.kept ? ' <button type="button" class="btn sm" data-act="fclear">CLEAR THE FILTERS</button>' : ''}</div>`;
  };
  function leaksHtml() {
    const rows = passing();
    const L = leaksOf(rows, S.group);
    const groups = `<div class="mh-lhead"><span class="seg-cap">GROUP BY</span><div class="seg">${GROUPS.map(([k, label]) =>
      `<button type="button" class="${S.group === k ? 'active' : ''}" data-act="lgroup" data-v="${k}">${label}</button>`).join('')}</div></div>`;
    if (!L.leaks.length) return noneHtml(L.hands, groups);
    const all = sortLeaks(L.leaks, S.lsort.key, S.lsort.dir);
    const shown = S.lall ? all : all.slice(0, LEAKS_SHOWN);
    S.leaks = shown.map(l => ({ label: 'Leak', text: `${l.where}: ${l.what}`, ids: l.ids, at: l.at }));
    const th = (key, label, tip) => {
      const on = S.lsort.key === key;
      return `<th class="r${on ? ' s' : ''}"><button type="button" data-lsort="${key}" data-tip="${esc(`${tip} Click to sort by it.`)}">${label}${on ? (S.lsort.dir < 0 ? ' ▾' : ' ▴') : ''}</button></th>`;
    };
    const pct = x => (x == null ? '' : pc(x));
    const row = (l, i) => {
      const hands = l.ids.length, share = L.lost > 0 ? l.lost / L.lost : 0;
      return `<tr class="mh-leak" data-leak="${i}" tabindex="0">` +
        `<td class="w"><span class="dim">${esc(l.where)}:</span> ${esc(l.what)}</td>` +
        `<td class="num">${many(l.times)}</td>` +
        `<td class="num">${l.you == null ? '' : `${l.kind} ${pct(l.you)}`}</td>` +
        `<td class="num dim">${l.solve == null ? '' : `${l.kind} ${pct(l.solve)}`}</td>` +
        `<td>${trackHtml(l.you, l.solve)}</td>` +
        `<td class="num">${many(l.mistakes)}</td>` +
        `<td class="lost"><span class="${share >= 0.1 ? 'bg' : share >= 0.04 ? 'sm' : ''}">${bbText(l.lost)}</span></td>` +
        `<td class="num dim">${l.per100 >= 0.995 ? l.per100.toFixed(1) : l.per100.toFixed(2)}</td>` +
        `${goCell(hands)}</tr>`;
    };
    const part = shown.reduce((x, l) => x + l.lost, 0);
    const foot = all.length > shown.length
      ? `<div class="mh-lfoot"><span>These ${shown.length} leaks are <b>${pc(L.lost > 0 ? part / L.lost : 0)}</b> of the ${bbText(L.lost)} bb lost.</span>` +
        `<button type="button" class="btn sm" data-act="lall">SHOW ALL ${all.length}</button></div>`
      : '';
    return `${groups}<table class="mh-list mh-leaks"><thead><tr><th>THE LEAK</th>${th('times', 'TIMES', LEAK_TIPS.times)}` +
      `<th class="r" data-tip="${esc(LEAK_TIPS.you)}">YOU</th>${SOLVE_TH}<th>${TRACK_KEY}</th>` +
      `${th('mistakes', 'MISTAKES', LEAK_TIPS.mistakes)}${th('lost', 'LOST, BB', LEAK_TIPS.lost)}<th class="r" data-tip="${esc(LEAK_TIPS.per100)}">PER 100 HANDS</th><th></th></tr></thead>` +
      `<tbody>${shown.map(row).join('')}</tbody></table>${foot}`;
  }
  // ---------------------------------------------------- you vs the solve --

  const STAT_TIPS = {
    times: 'How often the choice came up.',
    mistakes: 'The mistakes that move this number: doing it where the solve’s best play is something else, or not doing it where it is.',
    cost: 'What those mistakes gave up against the solve, in all.',
  };
  function statsHtml() {
    const rows = passing();
    const stats = statsOf(rows).filter(st => st.times);
    if (!stats.length) return noneHtml(0);
    const lost = rows.reduce((x, r) => x + r.lost, 0);
    S.leaks = stats.map(st => ({ label: 'Mistakes', text: st.name, ids: st.ids, at: st.at }));
    // one decimal where there are hands enough for it to mean something
    const pct = (x, st) => (x == null ? '' : st.times >= 2000 ? `${(x * 100).toFixed(1)}%` : pc(x));
    let group = '';
    const row = (st, i) => {
      const head = st.group === group ? '' : `<tr class="mh-sgroup"><td colspan="8">${group = st.group}</td></tr>`;
      const share = lost > 0 ? st.cost / lost : 0;
      const near = st.you != null && Math.abs(st.you - st.solve) < GAP_SHOWN;
      return `${head}<tr class="${st.ids.length ? 'mh-leak' : 'mh-still'}${near ? ' near' : ''}" ${st.ids.length ? `data-leak="${i}" tabindex="0"` : ''}>` +
        `<td class="w"><span data-tip="${esc(st.tip)}">${esc(st.name)}</span></td>` +
        `<td class="num dim">${many(st.times)}</td>` +
        `<td class="num">${pct(st.you, st)}</td>` +
        `<td class="num dim">${pct(st.solve, st)}</td>` +
        `<td>${trackHtml(st.you, st.solve)}</td>` +
        `<td class="num">${st.mistakes ? many(st.mistakes) : ''}</td>` +
        `<td class="lost"><span class="${share >= 0.1 ? 'bg' : share >= 0.04 ? 'sm' : ''}">${st.mistakes ? bbText(st.cost) : ''}</span></td>` +
        `${goCell(st.ids.length)}</tr>`;
    };
    const th = (label, tip) => `<th class="r" data-tip="${esc(tip)}">${label}</th>`;
    return `<table class="mh-list mh-leaks mh-stats"><thead><tr><th>HOW OFTEN YOU</th>${th('TIMES', STAT_TIPS.times)}` +
      `<th class="r" data-tip="${esc(LEAK_TIPS.you)}">YOU</th>${SOLVE_TH}<th>${TRACK_KEY}</th>` +
      `${th('MISTAKES', STAT_TIPS.mistakes)}${th('COST YOU, BB', STAT_TIPS.cost)}<th></th></tr></thead>` +
      `<tbody>${stats.map(row).join('')}</tbody></table>`;
  }

  // ------------------------------------------------------- preflop chart --

  const CHART_COLOR = { raise: '#c24346', call: '#5ca65f', check: '#5ca65f', fold: '#4a78c9' };
  const CHART_DOES = { raise: 'raises', call: 'calls', check: 'checks', fold: 'folds' };
  const CHART_TIPS = {
    solve: 'What the solve does with each hand, over the very times you were dealt it in this spot. A hand you were not dealt here is dark in both charts.',
    far: 'You made a mistake with this hand at least twice here, and at least every other time you were dealt it.',
  };
  const Cap = w => w.charAt(0).toUpperCase() + w.slice(1);
  // One cell: the kinds of action side by side, as wide as their share.
  function chartCell(cls, shares, kinds, far, attrs) {
    if (!shares) return `<button type="button" class="none" ${attrs}>${cls}</button>`;
    let bars = '', top = 'fold', most = -1;
    for (const k of kinds) {
      const x = shares[k] || 0;
      if (x > most) { most = x; top = k; }
      if (k !== 'fold' && x > 0.004) bars += `<i style="width:${(x * 100).toFixed(1)}%;background:${CHART_COLOR[k]}"></i>`;
    }
    return `<button type="button" class="${far ? 'far' : ''}" style="color:${textOn(CHART_COLOR[top])}" ${attrs}>${bars}<span>${cls}</span></button>`;
  }
  function chartHtml() {
    const rows = passing();
    const seen = chartSpots(rows);
    const spots = CHART_SPOTS.filter(([k]) => seen.spots[k]);
    const seats = seatsOf(S.rows), fs = S.filter.seats;
    const seatSeg = seats.length > 1 ? `<span class="seg-cap">SEAT</span><div class="seg">` +
      `<button type="button" class="${fs.size ? '' : 'active'}" data-act="cseat" data-v="">ALL</button>` +
      seats.map(p => `<button type="button" class="${fs.has(p) ? 'active' : ''}" data-act="cseat" data-v="${esc(p)}">${esc(p)}</button>`).join('') + `</div>` : '';
    if (!spots.length) return noneHtml(0, `<div class="mh-lhead">${seatSeg}</div>`);
    // the spot stays the picked one; before any pick, the first of the list that came up
    const pre = seen.spots[S.cspot] ? S.cspot : spots[0][0];
    const openers = pre === 'open' ? seats.filter(p => seen.vs[p]) : [];
    const vs = openers.includes(S.cvs) ? S.cvs : '';
    const head = `<div class="mh-lhead">${seatSeg}<span class="seg-cap">THE SPOT</span><div class="seg">${spots.map(([k, label]) =>
      `<button type="button" class="${k === pre ? 'active' : ''}" data-act="cspot" data-v="${k}" data-tip="${many(seen.spots[k])} times">${label}</button>`).join('')}</div>` +
      (openers.length > 1 ? `<span class="seg-cap">OPENED BY</span><div class="seg"><button type="button" class="${vs ? '' : 'active'}" data-act="cvs" data-v="">ANY</button>` +
        openers.map(p => `<button type="button" class="${p === vs ? 'active' : ''}" data-act="cvs" data-v="${esc(p)}" data-tip="${many(seen.vs[p])} times">${esc(p)}</button>`).join('') + `</div>` : '') + `</div>`;
    const ch = chartOf(rows, { pre, vs });
    const where = `${fs.size === 1 ? `${[...fs][0]}, ` : ''}${chartWords(pre, vs)}`;
    S.leaks = [];
    const link = (label, text, ids, at) => S.leaks.push({ label, text, ids, at }) - 1;
    let mine = '', theirs = '';
    for (let r = 0; r < 13; r++) for (let c = 0; c < 13; c++) {
      const cls = gridClass(r, c), cell = ch.cells[cls];
      if (!cell) { mine += chartCell(cls, null, [], false, 'disabled'); theirs += chartCell(cls, null, [], false, 'disabled'); continue; }
      const did = Object.fromEntries(ch.kinds.map(k => [k, (cell.did[k] || 0) / cell.times]));
      const lines = ch.kinds.filter(k => cell.did[k] || cell.solve[k] > 0.004).map(k => [Cap(k), `${cell.did[k] || 0} of ${cell.times}`, cell.n ? pc(cell.solve[k]) : '', CHART_COLOR[k]]);
      const note = cell.mistakes ? `${cell.mistakes === 1 ? '1 mistake' : `${cell.mistakes} mistakes`}, ${bbText(cell.lost)} bb lost` : cell.n ? 'No mistake' : 'The solve does not get here with these cards';
      const text = [`${cls} · ${where} · dealt ${cell.times === 1 ? 'once' : `${many(cell.times)} times`}`, ...lines.map(l => `${l[0]}: you ${l[1]}, the solve ${l[2] || 'never here'}`), `${note}.`, 'Click to see the hands.'].join('\n');
      const html = `<div class="rep-tip-heading"><b>${cls}</b><span class="dim">${esc(Cap(where))} · dealt ${cell.times === 1 ? 'once' : `${many(cell.times)} times`}</span></div>` +
        `<div class="mh-tip c3"><span></span><b>YOU</b><b>THE SOLVE</b>` +
        lines.map(l => `<span><i class="rep-tip-swatch" style="background:${l[3]}"></i>${l[0]}</span><span>${l[1]}</span><span>${l[2]}</span>`).join('') + `</div>` +
        `<div class="dim sr-tipnote">${esc(note)}. Click to see the hands.</div>`;
      const attrs = `data-leak="${link('Chart', `${cls} · ${where}`, cell.ids, cell.at)}" data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-follow-pointer`;
      mine += chartCell(cls, did, ch.kinds, cell.far, attrs);
      theirs += chartCell(cls, cell.n ? cell.solve : null, ch.kinds, false, attrs);
    }
    const keys = ch.kinds.filter(k => k !== 'check' || !ch.kinds.includes('call')).map(k => `<span><i style="background:${CHART_COLOR[k]}"></i>${k === 'call' && ch.kinds.includes('check') ? 'call or check' : k}</span>`).join('') +
      `<span><i class="none"></i>not dealt</span><span data-tip="${esc(CHART_TIPS.far)}"><i class="far"></i>far from the solve</span>`;
    const lost = ch.differ.reduce((x, d) => x + d.lost, 0);
    const boxes = ch.differ.map(d => {
      const words = d.did === d.best ? `You ${d.did} the wrong size` : `You ${d.did}, the solve ${CHART_DOES[d.best] || d.best}`;
      const shown = d.classes.slice(0, 14), more = d.classes.length - shown.length;
      const share = lost > 0 ? d.lost / lost : 0;
      return `<button type="button" class="mh-dbox" data-leak="${link('Chart', `${where}: ${words.charAt(0).toLowerCase()}${words.slice(1)}`, d.ids, d.at)}">` +
        `<span class="hd"><b>${words}</b><em class="${share >= 0.4 ? 'bg' : share >= 0.15 ? 'sm' : ''}">${bbText(d.lost)} bb</em></span>` +
        `<span class="cl">${shown.map(x => x.cls).join(' ')}${more > 0 ? ` <i>and ${more} more</i>` : ''}</span>` +
        `<span class="ft">${d.mistakes === 1 ? '1 time' : `${many(d.mistakes)} times`} · <u>SEE THE ${d.ids.length === 1 ? 'HAND' : 'HANDS'} ▸</u></span></button>`;
    }).join('');
    const sums = ch.n ? ch.kinds.filter(k => k === 'raise' || k === 'call').map(k => `You ${k} <b>${pc(ch.you[k])}</b> here, the solve <b>${pc(ch.solve[k])}</b>.`).join(' ') : '';
    return `${head}<div class="mh-chart">` +
      `<div class="g"><h4>WHAT YOU DID <em>${esc(where)} · ${ch.times === 1 ? 'once' : `${many(ch.times)} times`}</em></h4><div class="mh-grid">${mine}</div><div class="key">${keys}</div></div>` +
      `<div class="g"><h4>THE SOLVE, WITH THE SAME CARDS <button type="button" class="info-dot" aria-label="What the solve's chart is" data-tip="${esc(CHART_TIPS.solve)}">?</button></h4><div class="mh-grid">${theirs}</div></div>` +
      `<div class="df"><h4>WHERE YOU DIFFER</h4>${boxes || '<p class="dim">No mistakes in this spot.</p>'}${sums ? `<p>${sums}</p>` : ''}</div></div>`;
  }

  // ----------------------------------------------------------- over time --

  const BARS_SHOWN = 60;
  const per100Text = x => (x >= 0.995 ? x.toFixed(1) : x.toFixed(2));
  const SPAN_WORD = { sitting: ['Sitting', 'sittings'], week: ['Week', 'weeks'], month: ['Month', 'months'] };
  const VERDICT = {
    fixed: ['<i class="dn">▼</i> getting fixed', 'You make this mistake clearly less often now than at the start.'],
    worse: ['<i class="up">▲</i> getting worse', 'You make this mistake clearly more often now than at the start.'],
    same: ['no change', 'No clear change: the difference is within what chance gives with this many mistakes.'],
    early: ['too few to tell', 'Too few mistakes of this kind, then and now together, to say which way it goes.'],
  };
  // A small line of a leak's cost over the hands, oldest on the left.
  function sparkHtml(points) {
    if (points.length < 3) return '';
    const w = 150, h = 22, top = Math.max(...points, 1e-9);
    const xy = points.map((p, i) => [3 + i * (w - 6) / (points.length - 1), h - 3 - (p / top) * (h - 6)]);
    const [ex, ey] = xy[xy.length - 1];
    return `<svg class="mh-spark" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" aria-hidden="true"><polyline points="${xy.map(p => p.map(v => v.toFixed(1)).join(',')).join(' ')}"/><circle cx="${ex.toFixed(1)}" cy="${ey.toFixed(1)}" r="2.6"/></svg>`;
  }
  function timeHtml() {
    const rows = passing();
    const pick = by => periodsOf(rows, by);
    const by = S.tby || (['month', 'week'].find(k => pick(k).periods.length >= 3) || 'sitting');
    const P = pick(by);
    const seg = `<div class="mh-lhead"><span class="seg-cap">BY</span><div class="seg">${SPANS.map(([k, label]) =>
      `<button type="button" class="${k === by ? 'active' : ''}" data-act="tby" data-v="${k}">${label}</button>`).join('')}</div>` +
      (P.undated ? `<span class="dim" data-tip="A hand without a date in its file cannot be put on the line.">${many(P.undated)} hands without a date left out</span>` : '') + `</div>`;
    if (!P.periods.length) return noneHtml(0, seg);
    S.leaks = [];
    const link = (label, text, ids, at = {}) => S.leaks.push({ label, text, ids, at }) - 1;
    const shown = P.periods.slice(-BARS_SHOWN);
    // the scale goes by the bars with hands enough to mean something
    const solid = shown.filter(p => p.hands >= 50);
    const top = niceTop(Math.max(...(solid.length * 2 >= shown.length ? solid : shown).map(p => p.per100)));
    const hi = shown.reduce((a, p) => (p.per100 <= top && p.per100 > a.per100 ? p : a), { per100: -1 });
    const every = Math.ceil(shown.length / 14);
    const bars = shown.map((p, i) => {
      const over = p.per100 > top, h = Math.min(1, p.per100 / top) * 100;
      const said = shown.length <= 14 || i === 0 || i === shown.length - 1 || p === hi;
      const tip = `${p.title}${p.open ? ' so far' : ''}\n${many(p.hands)} ${p.hands === 1 ? 'hand' : 'hands'} · ${bbText(p.lost)} bb lost · ${per100Text(p.per100)} bb per 100 hands\nClick to see the hands.`;
      const label = i % every === 0 || i === shown.length - 1 && every === 1
        ? `<em>${esc(p.label)}${p.open ? ' so far' : ''}${shown.length <= 14 ? `<small>${p.sub ? `${esc(p.sub)} · ` : ''}${many(p.hands)}${i === 0 ? ' hands' : ''}</small>` : ''}</em>` : '';
      return `<button type="button" class="${p.hands < 50 || p.open ? 'thin' : ''}" data-leak="${link(SPAN_WORD[by][0], `${p.title}${p.open ? ' so far' : ''}`, p.ids)}" data-tip="${esc(tip)}">` +
        `<span class="col"><i style="height:${h.toFixed(1)}%">${said ? `<b>${over ? '▲ ' : ''}${per100Text(p.per100)}</b>` : over ? '<b>▲</b>' : ''}</i></span>${label}</button>`;
    }).join('');
    const ticks = [1, 0.5, 0].map(f => `<span style="bottom:${f * 100}%">${+(top * f).toFixed(2)}</span>`).join('');
    const note = P.periods.length > shown.length ? ` <em>the last ${shown.length} of ${many(P.periods.length)} ${SPAN_WORD[by][1]}</em>` : '';
    const chart = `<div class="mh-time"><h4>LOST TO MISTAKES, BB PER 100 HANDS${note}</h4>` +
      `<div class="mh-bars${shown.length > 30 ? ' tight' : ''}"><div class="ax">${ticks}</div><div class="plot">${bars}</div></div></div>`;
    const T = trendsOf(rows);
    let table = '';
    if (T?.leaks.length) {
      const years = T.then.from.slice(0, 4) !== T.now.to.slice(0, 4);
      const span = x => `${shortDay(x.from, years)} TO ${shortDay(x.to, years)}`.toUpperCase();
      const th = (label, tip) => `<th class="r" data-tip="${esc(tip)}">${label}</th>`;
      table = `<h4 class="mh-th4">YOUR BIGGEST LEAKS, THEN AND NOW, BB PER 100 HANDS</h4>` +
        `<table class="mh-list mh-leaks mh-trend"><thead><tr><th>THE LEAK</th><th data-tip="What the leak cost per 100 hands over the whole time, oldest hands on the left.">${span({ from: T.then.from, to: T.now.to })}</th>` +
        `${th(span(T.then), `Your first ${many(T.then.hands)} hands: the first third.`)}${th(span(T.now), `Your last ${many(T.now.hands)} hands: the last third.`)}<th></th><th></th></tr></thead><tbody>` +
        T.leaks.map(l => `<tr class="mh-leak" data-leak="${link('Leak', `${l.where}: ${l.what}`, l.ids, l.at)}" tabindex="0">` +
          `<td class="w"><span class="dim">${esc(l.where)}:</span> ${esc(l.what)}</td><td>${sparkHtml(l.points)}</td>` +
          `<td class="num dim">${l.then.toFixed(2)}</td><td class="num">${l.now.toFixed(2)}</td>` +
          `<td class="vd ${l.verdict}"><span data-tip="${esc(VERDICT[l.verdict][1])}">${VERDICT[l.verdict][0]}</span></td>${goCell(l.ids.length)}</tr>`).join('') +
        `</tbody></table>`;
    } else if (!T) {
      table = `<p class="mh-tnote dim">Then and now are compared from ${many(TREND_HANDS)} checked hands.</p>`;
    }
    return `${seg}${chart}${table}`;
  }

  // ------------------------------------------------------- opponents --

  // The filters that count here: when a hand was played and from where. One
  // that picks hands by what happened in them (3-bet pots, lost 5 bb) would
  // bend every number, so it is neither shown nor used.
  const POOL_KINDS = ['date', 'seats'];
  const POOL_TIPS = {
    times: 'How often one of them was in this spot and could have done it.',
    them: 'How often they did, all your opponents together.',
    you: 'How often you did in the same spot, in the same hands.',
    model: 'Opens the model editor of the Preflop Lab with these numbers filled in. Save it there, and any seat can play like them: before the flop and after it.',
    one: 'Counts the hands of this session.',
    all: 'Counts the hands of every session in your list, each hand once. Cash games and tournaments are never counted together: it is the kind this session is.',
    size: 'The middle one of all their first bets after the flop, as a share of the pot.',
  };
  // Reads every session once. Their list may change meanwhile (one is deleted, a
  // file is added): what was read for the list before is dropped then, however
  // late it comes.
  async function readPool() {
    const round = S.pool.round;
    if (S.pool.reading === round) return;   // on its way already
    S.pool.reading = round;
    const unread = [], docs = await sessionDocs(unread), hands = new Map();
    if (round !== S.pool.round) return;
    S.pool.reading = null;
    // a hand two sessions hold counts once, as the one that could read it has it (`newHands`)
    for (const [, doc] of docs) for (const h of doc.hands || []) if (!hands.has(h.id) || (hands.get(h.id).odd && !h.odd)) hands.set(h.id, h);
    S.pool.hands = [...hands.values()];
    S.pool.rows = S.pool.hands.map(hand => ({ hand }));
    S.pool.seats = null;
    S.pool.unread = unread.length;
    S.pool.key = '';   // the same hands may be other copies now
    if (S.view === 'them' && S.pool.all) { renderList(); renderFilters(); }
  }
  // The hands counted, and what was counted in them (kept until one of them changes).
  function pooled() {
    const f = { ...emptyFilter(), from: S.filter.from, to: S.filter.to, seats: S.filter.seats };
    const all = S.pool.all ? S.pool.hands : S.doc.hands;
    const tour = mostlyTour(S.doc.hands);   // the open session says which of the two all of them is about
    const key = JSON.stringify([S.pool.all || S.name, tour, all.map(h => h.id), f.from, f.to, [...f.seats]]);
    if (S.pool.key !== key) {
      const hands = anyOn(f) ? all.filter(hand => keeps(f, { hand })) : all;
      S.pool.got = { ...poolOf(hands, tour), kept: anyOn(f) ? { n: hands.length, of: all.length } : null };
      S.pool.key = key;
    }
    S.kept = S.pool.got.kept;
    return S.pool.got;
  }
  // Why hands are not counted, in the reader's own words, the most common first:
  // "a straddle (30), an extra blind was posted (5)".
  const whyLeft = why => {
    const list = Object.entries(why).sort((a, b) => b[1] - a[1]), more = list.slice(3).reduce((x, [, n]) => x + n, 0);
    return list.slice(0, 3).map(([w, n]) => (list.length === 1 ? w : `${w} (${many(n)})`)).join(', ') + (more ? `, other reasons (${many(more)})` : '');
  };
  function themHtml() {
    const seg = S.sessions.length > 1 ? `<span class="seg-cap">COUNTED IN</span><div class="seg">${[['', 'THIS SESSION'], ['all', 'ALL SESSIONS']].map(([v, label]) =>
      `<button type="button" class="${S.pool.all === !!v ? 'active' : ''}" data-act="pool" data-v="${v}" data-tip="${esc(POOL_TIPS[v || 'one'])}">${label}</button>`).join('')}</div>` : '';
    if (S.pool.all && !S.pool.hands) {
      S.kept = null;
      readPool();
      return `<div class="mh-lhead">${seg}</div><p class="mh-none">Reading your sessions…</p>`;
    }
    const { them, you, left, why: reasons } = pooled();
    // a session that could not be read is not passed over in silence: the numbers are without it
    const gone = S.pool.all ? S.pool.unread : 0;
    const unread = gone ? `<p class="mh-none">${gone < S.sessions.length ? `${many(gone)} of your ${many(S.sessions.length)} sessions could not be read and ${gone === 1 ? 'is' : 'are'} not counted.`
      : 'None of your sessions could be read.'} <button type="button" class="btn sm" data-act="pool-again">TRY AGAIN</button></p>` : '';
    if (!them.hands) {
      // no check is needed for this view, so the words of the others do not fit
      const why = left ? `${left === 1 ? 'The only hand here is' : `The ${many(left)} hands here are`} left out: ${esc(whyLeft(reasons))}.`
        : S.kept ? 'No hand passes these filters.' : 'There are no hands here yet.';
      return `<div class="mh-lhead">${seg}</div>${unread}${gone && gone === S.sessions.length ? '' : `<p class="mh-none">${why}</p>`}`;
    }
    const pct = (x, n) => (x == null ? '' : n >= 2000 ? `${(x * 100).toFixed(1)}%` : pc(x));
    let group = '';
    const line = (x, n, a, b, m) => {
      const head = x.group === group ? '' : `<tr class="mh-sgroup"><td colspan="5">${group = x.group}</td></tr>`;
      return `${head}<tr class="mh-still${n < FEW ? ' near' : ''}"><td class="w"><span data-tip="${esc(x.tip)}">${esc(x.name)}</span></td>` +
        `<td class="num dim">${many(n)}</td><td class="num">${pct(a, n)}</td><td class="num dim">${pct(b, m)}</td><td>${trackHtml(b, a)}</td></tr>`;
    };
    const share = t => (t.n ? t.did / t.n : null);
    const rows = NUMBERS.filter(x => them[x.key].n).map(x => line(x, them[x.key].n, share(them[x.key]), share(you[x.key]), you[x.key].n));
    if (them.bets.length) {
      rows.push(line({ group: 'THE SIZE OF THEIR BETS', name: 'Usual bet after the flop, share of the pot', tip: POOL_TIPS.size },
        them.bets.length, median(them.bets), median(you.bets), 0));
    }
    const th = (label, tip) => `<th class="r" data-tip="${esc(tip)}">${label}</th>`;
    return `<div class="mh-lhead">${seg}<span class="mh-poolof">All other players together, in ${many(them.hands)} ${them.hands === 1 ? 'hand' : 'hands'}</span>` +
      (openModel ? `<button type="button" class="btn sm" data-act="model" data-tip="${esc(POOL_TIPS.model)}">MAKE A PLAYER MODEL</button>` : '') + `</div>${unread}` +
      `<table class="mh-list mh-leaks mh-stats mh-them"><thead><tr><th>HOW OFTEN THEY</th>${th('TIMES', POOL_TIPS.times)}${th('THEY', POOL_TIPS.them)}${th('YOU', POOL_TIPS.you)}` +
      `<th><span class="mh-key"><i class="sv"></i>they</span><span class="mh-key"><i class="me"></i>you</span></th></tr></thead><tbody>${rows.join('')}</tbody></table>` +
      `<p class="mh-tnote dim">Grey rows were counted fewer than ${FEW} times and say little yet.${left ? ` ${many(left)} ${left === 1 ? 'hand is' : 'hands are'} left out: ${esc(whyLeft(reasons))}.` : ''}</p>`;
  }
  // The numbers as a player for the Preflop Lab, opened in its editor.
  function makeModel() {
    const { them } = pooled(), m = modelOf(them);
    const few = NUMBERS.filter(x => m.few.includes(x.key));
    const names = few.map(x => `${x.name.replace(/^… /, 'Fold ')}${/^(FLOP|TURN|RIVER)$/.test(x.group) ? ` on the ${x.group.toLowerCase()}` : ''}`);
    const from = S.pool.all ? 'all your sessions' : `“${titleOf(S.name)}”`, gone = S.pool.all ? S.pool.unread : 0;
    openModel({
      // the letters a saved player may have in its name
      label: (S.pool.all ? 'My opponents' : `Opponents ${titleOf(S.name)}`).replace(/[^\p{L}\p{N} ._-]/gu, '').replace(/\s+/g, ' ').trim(),
      stats: m.stats, postflop: m.postflop,
      note: `Everybody you played against in ${from}: ${many(them.hands)} hands.${gone ? ` ${many(gone)} ${gone === 1 ? 'session' : 'sessions'} could not be read and ${gone === 1 ? 'is' : 'are'} not in it.` : ''} The folds after the flop are for a pot of two players and the usual bet.` +
        (names.length ? ` ${names.length > 6 ? `${names.length} of the numbers were` : `${names.join(', ')}: ${names.length > 1 ? 'these were' : 'this was'}`} counted fewer than ${FEW} times and stay close to an average online player’s.` : ''),
    });
  }

  // A leak or a stat was clicked: the list, with only the hands of its mistakes.
  function openLeak(i) {
    const l = S.leaks?.[i];
    if (!l) return;
    S.leak = { label: l.label, text: l.text, ids: new Set(l.ids), at: l.at };
    S.view = 'hands'; S.open = null; S.step = null; S.all = false; S.sort = { key: 'lost', dir: -1 };
    renderViews(); renderList(); renderFilters();
    els.main.querySelector('#mh-views')?.scrollIntoView({ block: 'nearest' });
  }
  const VIEWS = [
    ['hands', 'HANDS', 'Every hand of the session, once checked the costliest first.'],
    ['leaks', 'LEAKS', 'Your mistakes added up by habit, the costliest first.'],
    ['stats', 'YOU VS THE SOLVE', 'How often you do each thing, beside how often the solve does it with the same cards.'],
    ['chart', 'PREFLOP CHART', 'What you did with every hand before the flop, beside the solve’s chart.'],
    ['time', 'OVER TIME', 'What your mistakes cost from one week or month to the next, and which ones you are fixing.'],
    ['them', 'OPPONENTS', 'What the other players at your tables did, beside what you did in the same hands. It needs no check, and it can become a player model to solve against.'],
  ];
  // what the others did needs no check, the rest does
  const NO_CHECK = ['hands', 'them'];
  const viewsHtml = () => `<div class="seg">${VIEWS.filter(([k]) => S.doc?.pre || NO_CHECK.includes(k)).map(([k, label, tip]) =>
    `<button type="button" class="${S.view === k ? 'active' : ''}" data-act="view" data-v="${k}" data-tip="${esc(tip)}">${label}</button>`).join('')}</div>`;
  function renderViews() {
    const box = els.main.querySelector('#mh-views');
    if (box) box.innerHTML = viewsHtml();
  }

  function renderList() {
    if (room.px && room.id !== S.open) setRoom(0);
    const box = els.main.querySelector('#mh-listbox');
    if (box) box.innerHTML = S.view === 'leaks' ? leaksHtml() : S.view === 'stats' ? statsHtml() : S.view === 'chart' ? chartHtml() : S.view === 'time' ? timeHtml() : S.view === 'them' ? themHtml() : listHtml();
    const sum = els.main.querySelector('#mh-fsum');
    if (sum) sum.innerHTML = keptHtml();
    placeMark();
  }

  // ----------------------------------------------------------- filters --

  // One line of buttons over the list; each opens a small box of picks.
  const FILTER_NAME = { date: 'Date', spot: 'Spot', seats: 'Seat', streets: 'Worst street', cards: 'Hole cards', lost: 'Lost', mark: 'Tag' };
  // the tags have a filter once there is one to look for
  const filterShown = k => k !== 'mark' || isOn(S.filter, k) || S.rows.some(r => isMarked(r.mark));
  const dayWords = (a, b) => (a && b ? daysText([a, b]) : dayText(a || b));
  const keptHtml = () => (S.kept
    ? `<span><b>${many(S.kept.n)}</b> of ${many(S.kept.of ?? S.rows.length)} hands${S.doc?.pre && S.kept.lost != null ? ` · ${bbText(S.kept.lost)} bb lost` : ''}</span>` +
      `<button type="button" class="mh-fx" data-act="fclear" data-tip="Takes every filter off.">CLEAR</button>`
    : '');
  // the leak whose hands the list shows, as one more button of the line
  const leakChip = () => (S.leak && S.view === 'hands'
    ? `<button type="button" class="mh-fb on mh-leakchip" data-act="lclear" data-tip="The list shows only these hands, and each opens at that decision. Click to show every hand again.">${esc(S.leak.label)}: <b>${esc(S.leak.text)}</b><em>✕</em></button>`
    : '');
  // The hands a filter's box is about: the session's, and in OPPONENTS over all
  // sessions the hands of all of them, since those are the ones it narrows.
  const boxRows = () => (S.view === 'them' && S.pool.all && S.pool.rows ? S.pool.rows : S.rows);
  const seatCounts = rows => { const n = {}; for (const r of rows) { const p = r.hand.seats[r.hand.hero]?.pos; if (p) n[p] = (n[p] || 0) + 1; } return n; };
  // are the two days of the filter the last `n` days of those hands?
  const lastDays = n => { const last = daysOf(boxRows()).last; return !!last && S.filter.to === last && S.filter.from === dayBefore(last, n - 1); };
  function popHtml(kind) {
    const f = S.filter, rows = boxRows(), own = rows === S.rows;
    const n = own ? S.counts || (S.counts = pickCounts(S.rows)) : { seats: S.pool.seats || (S.pool.seats = seatCounts(rows)) };
    const chip = (set, key, label, count) => `<button type="button" class="mh-pick${f[set].has(key) ? ' on' : ''}${count ? '' : ' zero'}" data-act="fpick" data-set="${set}" data-v="${esc(key)}" aria-pressed="${f[set].has(key)}">${set === 'tags' ? `<span class="mh-dot ${key}"></span>` : ''}${esc(label)}<i>${many(count || 0)}</i></button>`;
    const chips = (set, pairs) => `<div class="picks">${pairs.map(([k, label]) => chip(set, String(k), label, n[set][k])).join('')}</div>`;
    const off = isOn(f, kind) ? `<button type="button" class="mh-fx" data-act="fkind" data-k="${kind}">CLEAR</button>` : '';
    const head = text => `<div class="hd"><span>${text}</span>${off}</div>`;
    let body = '';
    if (kind === 'date') {
      const d = daysOf(rows);
      const lim = `min="${d.first}" max="${d.last}"`;
      body = head(d.first ? `Played ${esc(dayWords(d.first, d.last === d.first ? '' : d.last))}` : 'These hands have no dates') +
        `<div class="days"><label>From <input type="date" data-f="from" value="${esc(f.from)}" ${lim}></label><label>To <input type="date" data-f="to" value="${esc(f.to)}" ${lim}></label></div>` +
        `<div class="picks">${[[1, 'Last day played'], [7, 'Last 7 days'], [30, 'Last 30 days']].map(([v, label]) =>
          `<button type="button" class="mh-pick${lastDays(v) ? ' on' : ''}" data-act="fday" data-v="${v}" data-tip="Counted back from the last day of ${own ? 'this session' : 'your sessions'}, ${esc(dayText(d.last))}.">${label}</button>`).join('')}</div>`;
    } else if (kind === 'spot') {
      body = head('The pot before the flop') + chips('pots', POTS) +
        `<div class="hd"><span>Your part in it</span></div>` + chips('parts', PARTS) +
        `<div class="hd"><span>Players on the flop</span></div>` + chips('flops', FLOPS);
    } else if (kind === 'seats') {
      body = head('The seat you played from') + chips('seats', seatsOf(rows).map(p => [p, p]));
    } else if (kind === 'streets') {
      body = head('The street of your costliest decision') + chips('streets', STREETS);
    } else if (kind === 'lost') {
      body = head('What the hand lost against the solve') +
        `<div class="picks">${LOSSES.map(([v, label]) => `<button type="button" class="mh-pick${f.lost === v ? ' on' : ''}" data-act="flost" data-v="${v}">${label}</button>`).join('')}</div>` +
        `<div class="days"><label>At least <input type="number" min="0" step="0.5" data-f="lost" value="${f.lost >= 0.5 ? f.lost : ''}"> bb</label></div>`;
    } else if (kind === 'mark') {
      body = head('Your tag') + chips('tags', TAGS) + `<div class="hd"><span>Your note</span></div>` + chips('notes', NOTES);
    } else if (kind === 'cards') {
      let grid = '';
      for (let r = 0; r < 13; r++) for (let c = 0; c < 13; c++) {
        const k = gridClass(r, c), have = n.cards[k] || 0;
        grid += `<button type="button" class="${r === c ? 'p' : r < c ? 's' : 'o'}${f.cards.has(k) ? ' on' : ''}${have ? '' : ' zero'}" data-act="fcard" data-v="${k}" data-tip="${k}: ${have === 1 ? '1 hand' : `${many(have)} hands`} in this session" aria-pressed="${f.cards.has(k)}">${k}</button>`;
      }
      body = head('Click the hands to show') +
        `<div class="picks">${Object.entries(SHAPES).map(([name, [label, list]]) => `<button type="button" class="mh-pick${list.every(k => f.cards.has(k)) ? ' on' : ''}" data-act="fshape" data-v="${name}">${label}</button>`).join('')}</div>` +
        `<div class="mh-cgrid">${grid}</div>`;
    }
    return `<div class="mh-pop ${kind}" id="mh-pop" role="group" aria-label="${FILTER_NAME[kind]} filter">${body}</div>`;
  }
  function filtersHtml() {
    if (!S.doc?.hands?.length) return '';
    const f = S.filter;
    const btn = k => `<button type="button" class="mh-fb${isOn(f, k) ? ' on' : ''}${S.pop === k ? ' open' : ''}" data-act="fpop" data-k="${k}" aria-expanded="${S.pop === k}">${FILTER_NAME[k]}: <b>${esc(kindText(f, k, dayWords))}</b><em>▾</em></button>`;
    return `<span class="k">FILTERS</span>${(S.view === 'them' ? POOL_KINDS : KINDS).filter(filterShown).map(btn).join('')}${leakChip()}<span class="mh-fsum" id="mh-fsum">${keptHtml()}</span>${S.pop ? popHtml(S.pop) : ''}`;
  }
  // The open box sits under its button, inside the line's width.
  function placePop() {
    const bar = els.main.querySelector('#mh-filters'), pop = bar?.querySelector('#mh-pop'), btn = bar?.querySelector('.mh-fb.open');
    if (!pop || !btn) return;
    pop.style.left = `${Math.max(0, Math.min(btn.offsetLeft, bar.clientWidth - pop.offsetWidth))}px`;
    pop.style.top = `${btn.offsetTop + btn.offsetHeight + 4}px`;
  }
  function renderFilters() {
    const bar = els.main.querySelector('#mh-filters');
    if (!bar) return;
    bar.innerHTML = filtersHtml();
    placePop();
  }
  // A filter changed: the list from its top, and the words on the buttons.
  // `typed` leaves the open box alone, so a box being typed in keeps its place.
  function filtered(typed = false) {
    S.all = false; S.lall = false;
    renderList();
    if (!typed) return void renderFilters();
    for (const b of els.main.querySelectorAll('#mh-filters .mh-fb[data-k]')) {
      b.classList.toggle('on', isOn(S.filter, b.dataset.k));
      b.querySelector('b').textContent = kindText(S.filter, b.dataset.k, dayWords);
    }
    for (const b of els.main.querySelectorAll('#mh-pop [data-act="fday"]')) b.classList.toggle('on', lastDays(+b.dataset.v));
    for (const b of els.main.querySelectorAll('#mh-pop [data-act="flost"]')) b.classList.toggle('on', S.filter.lost === +b.dataset.v);
    placePop();
  }
  function closePop(focus = false) {
    if (!S.pop) return;
    const k = S.pop;
    S.pop = null;
    renderFilters();
    if (focus) els.main.querySelector(`.mh-fb[data-k="${k}"]`)?.focus();
  }
  function clearKind(kind) {
    const f = S.filter;
    if (kind === 'date') { f.from = ''; f.to = ''; }
    else if (kind === 'spot') { f.pots.clear(); f.parts.clear(); f.flops.clear(); }
    else if (kind === 'lost') f.lost = 0;
    else if (kind === 'mark') { f.tags.clear(); f.notes.clear(); }
    else f[kind].clear();
  }
  // A click on something of the filters; false when it was not one.
  function filterClick(t) {
    const el = t.closest('[data-act]'), act = el?.dataset.act, v = el?.dataset.v, f = S.filter;
    if (act === 'fpop') { S.pop = S.pop === el.dataset.k ? null : el.dataset.k; renderFilters(); return true; }
    if (act === 'fclear') { S.filter = emptyFilter(); S.pop = null; S.leak = null; filtered(); return true; }
    if (act === 'lclear') { S.leak = null; S.open = null; filtered(); return true; }
    if (act === 'fkind') clearKind(el.dataset.k);
    else if (act === 'fpick') toggle(f, el.dataset.set, v);
    else if (act === 'fcard') toggle(f, 'cards', v);
    else if (act === 'fshape') toggleShape(f, v);
    else if (act === 'flost') f.lost = +v || 0;
    else if (act === 'fday') {
      const last = daysOf(boxRows()).last;
      if (lastDays(+v)) { f.from = ''; f.to = ''; } else if (last) { f.from = dayBefore(last, +v - 1); f.to = last; }
    } else return !!t.closest('#mh-pop');
    filtered();
    return true;
  }

  // How fast the flops go: over about the last minute once the page has
  // watched that long, the average of the check until then. The tooltip says
  // which, and gives the other.
  function paceHtml(run) {
    const solved = run.done - (run.left || 0);   // one left out as too big took no time
    if (!(solved > 0)) return `running ${esc(ranText((Date.now() - run.since) / 1000))}`;
    const all = run.seconds / solved, now = recentPace(run.marks);
    if (now == null) return `<span data-tip="The average over the ${many(solved)} flops solved in this check so far.">${esc(paceText(all))} so far</span>`;
    return `<span data-tip="How fast the flops went over about the last minute of solving. The average over the whole check so far is ${esc(paceText(all))}.">${esc(paceText(now))} now</span>`;
  }

  // The CHECK button, the progress beside it and the game it runs against.
  function runHtml() {
    const doc = S.doc;
    if (!doc) return '';
    const run = runningHere() ? S.run : null;
    const other = S.run && !run;
    const waiting = S.rows.filter(r => r.waits).length;
    let left = '';
    if (run) {
      let what;
      if (run.phase === 'pre') what = `<b>Checking before the flop:</b> hand ${many(Math.min(run.done + 1, run.total))} of ${many(run.total)}`;
      else if (run.sizing) what = `<b>Sizing up the flops:</b> ${many(run.done)} of ${many(run.total)} · the quickest are solved first`;
      else {
        // the hand whose flop is on the solver now, then the pace and what is left
        const now = run.hand ? doc.hands.find(h => h.id === run.hand) : null;
        const [say, tip] = leftText(run);
        const bits = [
          `<b>Solving flop ${many(Math.min(run.done + 1, run.total))} of ${many(run.total)}</b>`,
          now && now.board.length >= 3 ? `<span class="nw">${cards(now.cards)} on ${cards(now.board.slice(0, 3))}</span>` : '',
          // the server's clock moves when a flop ends: until the first one has, the page counts
          paceHtml(run),
          tip ? `<span data-tip="${esc(tip)}">${esc(say)}</span>` : esc(say),
          run.left ? `<span data-tip="Too big for the graphics card, so not solved: GPU only is ticked. Their rows say so.">${many(run.left)} left out</span>` : '',
        ];
        what = bits.filter(Boolean).join(' · ');
      }
      // the bar goes by the number of flops, like the words beside it
      const share = barShare(run);
      const barTip = run.sizing ? 'The flops are solved once they are sized up.' : `${many(run.done)} of ${many(run.total)} flops solved`;
      left = `<span class="mh-prog on" role="status"><button type="button" class="btn danger sm" data-act="stop" ${run.stopping ? 'disabled' : ''} data-tip="Stops the check. Flops already solved are kept, and CHECK THE REST goes on from there.">${run.stopping ? 'STOPPING…' : 'STOP'}</button>` +
        `<span class="mh-live"></span><span class="mh-progbar" data-tip="${esc(barTip)}"><i style="width:${Math.max(share * 100, run.done ? 1 : 0).toFixed(1)}%"></i></span><span>${what}</span></span>`;
    } else {
      const can = !!S.game && !other;
      const why = other ? 'Another session is being checked. This one can be checked when it ends.' : S.gameWhy;
      const off = can ? '' : `disabled`;
      if (!doc.pre) {
        left = `<span ${can ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn primary sm" data-act="check" ${off}>CHECK ${doc.hands.length === 1 ? 'THIS HAND' : `${doc.hands.length} HANDS`}</button></span>`;
      } else {
        // how many hands the button is for, and how many of them were left out as too big before
        const big = S.rows.filter(r => r.waits && r.tag === TOO_BIG).length;
        const hands = n => `${many(n)} hand${n === 1 ? '' : 's'}`;
        const restTip = `Solves the flop${waiting === 1 ? '' : 's'} of the ${hands(waiting)} whose flop is not solved yet. Everything checked so far is kept.`;
        const bigTip = `The flop${big === 1 ? '' : 's'} of ${big === waiting ? (big === 1 ? 'this hand' : 'these hands') : `${many(big)} of these hands`} did not fit the graphics card last time. ` +
          (gpuOnly() ? 'With GPU only ticked they are tried again, and left out again unless the card has more room now. Untick GPU only to solve them on the processor, which is slow.' : 'GPU only is not ticked, so this time they are solved on the processor, which is slow.');
        const fresh = doc.hands.filter(h => !doc.pre[h.id]).length;
        const newBtn = !fresh ? '' : `<span ${can ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn primary sm" data-act="new" ${off} data-tip="Checks the hands typed in since the last check. The others keep theirs, unless another game is open in the Preflop Lab now, or its locks have changed: then every hand is checked against that one.">CHECK THE ${fresh === 1 ? 'NEW HAND' : `${fresh} NEW HANDS`}</button></span>`;
        left = newBtn + (waiting ? `<span ${can || !other ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn primary sm" data-act="rest" ${other ? 'disabled' : ''} data-tip="${esc(restTip)}">CHECK THE REST · ${hands(waiting).toUpperCase()}</button></span>` +
          (big ? `<span class="mh-big" data-tip="${esc(bigTip)}">${many(big)} too big for the GPU</span>` : '') : '') +
          `<span ${can ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn sm" data-act="check" ${off} data-tip="Checks every hand again, against the game that is open in the Preflop Lab now.">CHECK AGAIN</button></span>`;
      }
    }
    // how the flops are solved: shown where a check can be started, or could be with the flops of three ticked again
    if (!run && canChoose() && (!doc.pre || waiting || S.game || S.rows.some(r => r.of3 && !r.flop))) {
      const seg = (v, label, tip) => `<button type="button" data-act="order" data-v="${v}" class="${S.opts.order === v ? 'active' : ''}" aria-pressed="${S.opts.order === v}" data-tip="${esc(tip)}">${label}</button>`;
      left += `<span class="mh-opts"><span class="seg" role="group" aria-label="The order the flops are solved in">` +
        seg('quickest', 'QUICKEST FIRST', 'Solves the small flops first, so most hands are checked early and the long solves come last.') +
        seg('file', 'FILE ORDER', 'Solves the flops in the order of the hands in your file.') + `</span>` +
        (S.card ? `<label class="chk" data-tip="Never solves a flop on the processor. A flop too big for the graphics card is left out and marked, and the check stops with a note if the card cannot be used. Without the tick such a flop is solved on the processor, which can take many minutes."><input type="checkbox" data-act="gpuonly" ${S.opts.gpuOnly ? 'checked' : ''}> GPU only</label>` : '') +
        (three() ? `<label class="chk" data-tip="Solves the flops that three players saw too, after all the others. They take longer than a flop of two players. Without the tick each of these hands has its own button, CHECK THIS FLOP. A flop with four or more players is not checked."><input type="checkbox" data-act="three3" ${S.opts.three ? 'checked' : ''}> include 3-way flops</label>` : '') + `</span>`;
    }
    // the flops go by the game the hands were walked down, whatever is open in the Lab by now
    const g = !doc.pre || (run?.phase === 'pre' && !run.same) ? S.game : doc.game;
    const how = `Before the flop every hand is walked down the game open in the Preflop Lab; a hand with fewer players is played from the later seats. A hand that ${three() ? 'two or three' : 'two'} players take to the flop then gets its own flop solve, with the ranges that reach it and the bet sizes really used. What a decision lost is what the best solved action is worth with your cards, less what yours is worth.`;
    const gameLine = g
      ? `${doc.pre && !run ? 'Checked against' : 'Checks against'} the Preflop Lab game: <b>${esc(g.text)}</b>${g.models ? ' <span class="mh-tag" data-tip="A seat of this game plays a player model, so the check is against that table, not against GTO.">player model</span>' : ''}${g.locks ? ' <span class="mh-tag" data-tip="Decisions of this game are locked in the Preflop Lab, so the check is against the game with your locks, not against GTO.">locked decisions</span>' : ''}${roughTag(g.gap)}`
      : S.game === undefined ? 'Looking at the game in the Preflop Lab…' : `<span class="warn">${esc(S.gameWhy || '')}</span>`;
    // another session's check is running: say so here too, with the way to it
    const elsewhere = other
      ? `<span class="mh-prog" role="status"><span class="mh-live"></span><span>“${esc(titleOf(S.run.name))}” is being checked: ${esc(busyText(S.run).replace('checking hands · ', ''))}</span>` +
        `<button type="button" class="btn sm" data-act="goto" data-tip="Opens the session that is being checked, where STOP is.">SHOW IT</button></span>`
      : '';
    return `${left}${elsewhere}<span class="mh-game">${gameLine} <button type="button" class="info-dot" aria-label="How the check works" data-tip="${esc(how)}">?</button></span>` +
      (S.note && !S.noteFor ? `<span class="mh-note" role="alert">${esc(S.note)}</span>` : '');
  }
  function renderRun() {
    const box = els.main.querySelector('#mh-run');
    if (box) box.innerHTML = runHtml();
    live.redraw();
  }

  function shortHtml(sum, waiting) {
    const n = sum.checked + sum.partly;
    if (!n) return `<p>None of these hands could be checked against this game. Point at a grey tag in the list to see why.</p>`;
    const wait = waiting ? ` <span class="dim">${waiting} flop${waiting === 1 ? ' is' : 's are'} still to be solved, so this is not the whole picture yet.</span>` : '';
    if (sum.lost < NOISE_BB) return `<p>Nothing given up against the solve in ${n} hand${n === 1 ? '' : 's'}.${wait}</p>`;
    const top = Object.entries(sum.streets).sort((a, b) => b[1] - a[1])[0];
    const leak = sum.leak
      ? ` Most of it comes from one place: <span class="bad">${esc(sum.leak.text)}</span> (${sum.leak.hands} hands, ${bbText(sum.leak.lost)} bb).`
      : top[1] >= 0.5 * sum.lost && top[1] < sum.lost - NOISE_BB ? ` Most of it went ${top[0] === 'pre' ? 'before the flop' : `on the ${STREET_NAME[top[0]].toLowerCase()}`}.` : '';
    return `<p>You gave up <b>${bbText(sum.lost)} bb</b> against the solve in ${n} hand${n === 1 ? '' : 's'}, <b>${num(sum.per100)} bb per 100 hands</b>.${leak}${wait}</p>`;
  }

  function render() {
    const doc = S.doc;
    // the leaks need a check; a session that lost its own goes back to the list
    if (doc && !doc.pre && !NO_CHECK.includes(S.view)) S.view = 'hands';
    if (!doc) {
      els.main.innerHTML = `<div class="mh-empty"><h1>My Hands</h1><p>${S.name ? esc(S.note || 'Loading…')
        : 'Drop a hand history file or enter a live hand. Each hand is checked against the solve, and the list shows where your play cost the most, worst first.'}</p></div>`;
      return;
    }
    const scored = S.rows.filter(r => r.score);
    const sum = doc.pre ? sessionSummary(scored.map(r => r.score)) : null;
    const waiting = S.rows.filter(r => r.waits).length;
    const meta = [`${doc.hands.length} ${doc.hands.length === 1 ? 'hand' : 'hands'}`];
    if (sum) {
      // a hand whose flop is still to be solved is checked in part until it is
      const soon = S.rows.filter(r => r.job && !r.flop && r.score && !r.score.tag).length;
      sum.checked -= soon;
      sum.partly += soon;
      meta.push(`${sum.checked} checked in full`);
      if (sum.partly) meta.push(`<span data-tip="A hand is checked in part when the play leaves what the solve covers: ${three() === 'on' ? 'four' : 'three'} or more players on the flop, or a play the solve never makes. The grey tag in its row says which.">${sum.partly} in part</span>`);
      const fresh = doc.hands.filter(h => !doc.pre[h.id]).length;
      if (fresh) meta.push(`${fresh} not checked yet`);
      if (sum.unchecked) meta.push(`<span data-tip="Hands that do not fit the game: more players than it has seats, a straddle, a tournament hand with other stacks. The grey tag in the row says which.">${sum.unchecked} not checked</span>`);
    }
    const tiles = sum ? `<div class="mh-tiles">` + [['pre', 'Lost before the flop'], [0, 'Lost on the flop'], [1, 'Lost on the turn'], [2, 'Lost on the river']]
      .map(([k, label]) => `<div><small>${label}</small><b>${bbText(sum.streets[k])}<em>bb</em></b></div>`).join('') + `</div>` : '';
    els.main.innerHTML =
      `<h1>${esc(doc.title || doc.name)}</h1>` +
      `<div class="mh-meta">${meta.join(' · ')}</div>` +
      `<div class="mh-run" id="mh-run">${runHtml()}</div>` +
      (sum ? `<div class="mh-short"><div class="k">IN SHORT</div>${shortHtml(sum, waiting)}</div>${tiles}` : '') +
      `<div class="mh-views" id="mh-views">${viewsHtml()}</div><div id="mh-listbox"></div>`;
    renderList();
    // the filters sit over the list, in a box of their own so that the list
    // can be drawn again under an open one
    const list = els.main.querySelector('#mh-listbox');
    list.insertAdjacentHTML('beforebegin', `<div class="mh-filters" id="mh-filters">${filtersHtml()}</div>`);
    placePop();
  }

  // ----------------------------------------------------------- events --

  function browse(id) {
    const r = S.rows.find(x => x.hand.id === id);
    if (!r?.job || !r.flop?.ok) return;
    const post = r.entries.filter(e => e.d && e.street !== 'pre');
    const at = r.worst && r.worst.street !== 'pre' ? r.worst : post[post.length - 1];
    if (!at) return;
    const job = unpackJob(r.job, S.doc.ranges || []);
    const steps = job.steps.slice(0, (at.d.path || []).length), cell = browseCell(r.hand.cards);
    if (job.three) {
      const menus = browseThree(job, r.flop.menu);
      return void openHand({ spot: { ...job.three.spot, ...menus.at(-1), add_allin: false }, board: job.three.spot.board, menus, steps, player: job.hero, cell });
    }
    // Bet sizing gets the hand's real sizes with common ones beside them, as
    // wide as the machine has room for; the tree is then another one than the
    // check's, so the decision is found again by the hand's own steps
    openHand({
      spot: job.spot, board: job.spot.board, menus: browseMenus(r.hand),
      steps, player: job.hero, cell,
    });
  }

  els.main.addEventListener('click', e => {
    const t = e.target;
    if (t.closest('.info-dot')) return;
    const sort = t.closest('[data-sort]');
    if (sort) {
      const key = sort.dataset.sort;
      S.sort = S.sort.key === key ? { key, dir: -S.sort.dir } : { key, dir: key === 'lost' ? -1 : 1 };
      renderList();
      return;
    }
    const lsort = t.closest('[data-lsort]');
    if (lsort) {
      const key = lsort.dataset.lsort;
      S.lsort = S.lsort.key === key ? { key, dir: -S.lsort.dir } : { key, dir: -1 };
      renderList();
      return;
    }
    if (filterClick(t)) return;
    const act = t.closest('[data-act]')?.dataset.act;
    if (act === 'check') return void check('all');
    if (act === 'rest') return void check('rest');
    if (act === 'new') return void check('new');
    if (act === 'tedit') return void changeTyped(t.closest('[data-act]').dataset.id);
    if (act === 'tdel') return void deleteTyped(t.closest('[data-act]').dataset.id);
    if (act === 'stop') return void stop();
    if (act === 'all') { S.all = true; renderList(); return; }
    if (act === 'view') {
      const v = t.closest('[data-act]').dataset.v;
      if (v === S.view) return;
      // back at the leaks, the list is every hand's again
      S.view = v; S.open = null; S.step = null; S.lall = false; S.pop = null;
      if (v !== 'hands') S.leak = null;
      renderViews(); renderList(); renderFilters();
      return;
    }
    if (act === 'pool') { S.pool.all = t.closest('[data-act]').dataset.v === 'all'; renderList(); renderFilters(); return; }
    // the list too: a session deleted in another window is not missing
    if (act === 'pool-again') return void loadSessions().then(wrong => { if (wrong) toast(plain(wrong), true); });
    if (act === 'model') return void makeModel();
    if (act === 'lgroup') { S.group = t.closest('[data-act]').dataset.v; S.lall = false; renderList(); return; }
    if (act === 'lall') { S.lall = true; renderList(); return; }
    if (act === 'cspot') { S.cspot = t.closest('[data-act]').dataset.v; S.cvs = ''; renderList(); return; }
    if (act === 'tby') { S.tby = t.closest('[data-act]').dataset.v; renderList(); return; }
    if (act === 'cvs') { S.cvs = t.closest('[data-act]').dataset.v; renderList(); return; }
    // the chart's seat is the filter's: one seat, or every seat
    if (act === 'cseat') { const v = t.closest('[data-act]').dataset.v; S.filter.seats = new Set(v ? [v] : []); filtered(); return; }
    const leak = t.closest('[data-leak]');
    if (leak) return void openLeak(+leak.dataset.leak);
    if (act === 'browse') return void browse(t.closest('[data-act]').dataset.id);
    if (act === 'why') return void solveOne(t.closest('[data-act]').dataset.id);
    if (act === 'flop3') return void solveOne(t.closest('[data-act]').dataset.id);
    if (act === 'answer') return void solveOne(t.closest('[data-act]').dataset.id, true);
    if (act === 'goto') return void (S.run && select(S.run.name));
    if (act === 'order') { S.opts.order = t.closest('[data-act]').dataset.v === 'file' ? 'file' : 'quickest'; keepOpts(); renderRun(); return; }
    if (act === 'gpuonly') { S.opts.gpuOnly = !!t.closest('[data-act]').checked; keepOpts(); renderRun(); return; }
    if (act === 'three3') { S.opts.three = !!t.closest('[data-act]').checked; keepOpts(); rebuild(); renderSide(); render(); return; }
    if (act === 'step') return void stepTo(+t.closest('[data-act]').dataset.to);
    if (act === 'mark') { const b = t.closest('[data-act]'); return void openMark(b.dataset.id, b); }
    if (act === 'fold') return void foldBlock(t.closest('[data-act]').dataset.v);
    const row = t.closest('.mh-row');
    if (row) { S.open = S.open === row.dataset.id ? null : row.dataset.id; S.step = null; renderList(); }
  });
  // a day or a number typed into an open filter
  els.main.addEventListener('input', e => {
    const key = e.target?.dataset?.f;
    if (!key || !e.target.closest('#mh-pop')) return;
    if (key === 'lost') S.filter.lost = Math.max(0, parseFloat(e.target.value) || 0);
    else S.filter[key] = /^\d{4}-\d{2}-\d{2}$/.test(e.target.value) ? e.target.value : '';
    filtered(true);
  });
  // an open filter closes on a click anywhere else, and on Escape
  document.addEventListener('click', e => {
    if (S.pop && !e.target.closest?.('#mh-pop, [data-act="fpop"], [data-act="fkind"]')) closePop();
  });
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && S.pop) { e.preventDefault(); closePop(true); }
  });
  // the arrow keys step the open hand's replay
  document.addEventListener('keydown', e => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    if (e.altKey || e.ctrlKey || e.metaKey || /^(INPUT|TEXTAREA|SELECT)$/.test(e.target?.tagName || '')) return;
    const box = els.main.querySelector('.mh-replay');
    if (!box || !box.offsetParent) return;
    e.preventDefault();
    stepTo(+box.dataset.at + (e.key === 'ArrowLeft' ? -1 : 1));
  });
  els.main.addEventListener('keydown', e => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    const leak = e.target.closest?.('.mh-leak');
    if (leak && e.target === leak) { e.preventDefault(); openLeak(+leak.dataset.leak); return; }
    const row = e.target.closest?.('.mh-row');
    if (!row || e.target !== row) return;
    e.preventDefault();
    S.open = S.open === row.dataset.id ? null : row.dataset.id;
    S.step = null;
    renderList();
    els.main.querySelector(`.mh-row[data-id="${CSS.escape(row.dataset.id)}"]`)?.focus();
  });
  els.sessions.addEventListener('click', e => {
    const del = e.target.closest('[data-del]');
    if (del) { e.stopPropagation(); remove(del.dataset.del); return; }
    const item = e.target.closest('.mh-lib');
    if (!item) return;
    live.leave();
    if (item.dataset.name !== S.name) select(item.dataset.name);
  });
  els.sessions.addEventListener('keydown', e => {
    if (e.key !== 'Enter') return;
    const item = e.target.closest?.('.mh-lib');
    if (!item || e.target !== item) return;
    live.leave();
    if (item.dataset.name !== S.name) select(item.dataset.name);
  });
  els.liveOpen.addEventListener('click', () => { if (!live.isOpen()) openLive(); });
  els.file.addEventListener('change', () => { addFiles(els.file.files); els.file.value = ''; });
  for (const type of ['dragenter', 'dragover']) {
    els.drop.addEventListener(type, e => { e.preventDefault(); els.drop.classList.add('over'); });
  }
  els.drop.addEventListener('dragleave', () => els.drop.classList.remove('over'));
  els.drop.addEventListener('drop', e => {
    e.preventDefault();
    els.drop.classList.remove('over');
    addFiles(e.dataTransfer?.files);
  });

  // ------------------------------------------------------------ start --

  let started = false;
  /** The tab was opened: the sessions, a check that is still running, and
   *  the game the next check would use. */
  async function show() {
    if (!started) {
      started = true;
      render();
      await loadSessions();
      try { S.level = (await api.version()).server_level || 0; } catch { /* an older server */ }
      try {
        const st = await api.handsStatus();
        if (st.running && !S.run) attach(st);
      } catch { /* an older server: the side panel says so */ }
      if (!S.name && S.sessions.length) await select(S.run?.name || S.sessions[0].name);
      else { renderSide(); render(); }
    }
    refreshGame();
  }

  /** Show a session's hand at one of the user's decisions (from Practice):
   *  the list holds only that hand until its chip is cleared. */
  async function openAt(name, id, k) {
    await show();
    if (S.name !== name) await select(name);
    const r = S.rows.find(x => x.hand.id === id);
    if (!r) return;
    S.filter = emptyFilter(); S.pop = null; S.view = 'hands'; S.all = false;
    S.leak = { label: 'From Practice', text: preWords(r.hand), ids: new Set([id]), at: { [id]: k } };
    S.open = id; S.step = frameOfMine(replayFrames(r.hand), k);
    render(); renderViews(); renderFilters(); renderList();
    els.main.querySelector('.mh-openrow')?.scrollIntoView({ block: 'nearest' });
  }

  watch(true);
  return {
    show,
    openAt,
    /** A running check in a few words for the top bar ('' when none runs). */
    busy: () => busyText(S.run),
  };
}
