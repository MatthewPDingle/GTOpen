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
import { readHistory, stakesLabel, usualBb } from './hand_history.js';
import {
  walkPreflop, flopJob, handScore, sessionSummary, counted, bestAction, mixOf, inTheMix,
  gameNotes, gameFit, STREET_NAME, bbText, NOISE_BB, RANKS, browseMenus,
} from './hand_check.js';
import { preWords, timeline, num, sideWords } from './hand_words.js';
import { replayFrames, stepWords, frameOfMine, endWords, handNet, netText, uncalled } from './hand_replay.js';
import { tableHtml, cardHtml as card, cardsHtml as cards } from './hand_table.js';
import { RARE_STEP } from './preflop_reach.js';
import { leaksOf, sortLeaks, statsOf, GROUPS, CHART_SPOTS, chartSpots, chartOf, chartWords } from './hand_leaks.js';
import { textOn } from './cell_text.js';
import { decisionWhys, whyNote, lacksWhy, namesOld, staleBluff, bluffNote } from './hand_why.js';
import { oddsOf, oddsNote, lacksOdds } from './hand_odds.js';
import { WHO_LEVEL, lacksWho, whoAbout, sharePct, oftenPct, bbSigned, replyVerb } from './hand_who.js';
import { WHY_COLORS, WHY_COST } from './why.js';
import { SPANS, TREND_HANDS, periodsOf, trendsOf, niceTop, shortDay } from './hand_trend.js';
import { initLivePage, PHONE } from './live_page.js';
import {
  emptyFilter, keeps, anyOn, isOn, KINDS, kindText, toggle, toggleShape, SHAPES, gridClass, pickCounts, seatsOf, daysOf, dayBefore,
  POTS, PARTS, FLOPS, STREETS, LOSSES,
} from './hand_filter.js';

/** After the flop an action counts as solved from this share of the range
 *  (`PLAYED` in the solver). */
const PLAYED = 0.05;
const played = d => (d.street === 'pre' ? RARE_STEP : PLAYED);
/** Said where a hand typed in has no ending. */
const NO_END_TYPED = 'You did not say who won this hand. CHANGE THIS HAND adds it.';
/** Said where a hand read in before 1.48 has no ending. */
const NO_END = 'How this hand ended is not stored yet. Drop your hand history file on My Hands again and it is added. Nothing is checked again.';
/** The RESULT column's heading tip. */
const NET_TIP = 'What you won or lost in the hand, in big blinds: what you took from the pot less what you put in. Click to sort by it, biggest loss first.';
/** Rows drawn before SHOW ALL is pressed. */
const ROWS_SHOWN = 200;
/** Leaks drawn before SHOW ALL is pressed. */
const LEAKS_SHOWN = 12;
/** The gap between the user and the solve is drawn from this many points,
 *  and drawn as a big one from that many. */
const GAP_SHOWN = 0.05, GAP_BIG = 0.12;

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const pc = x => `${Math.round((x || 0) * 100)}%`;
const lossClass = x => (x < NOISE_BB ? 'ok' : x < 1 ? 'sm' : 'bg');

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
 *  ('quickest' first, or the 'file' order) and whether a flop may be solved
 *  on the processor (`gpuOnly` says no). */
export function readOpts(text) {
  let o = {};
  try { o = JSON.parse(text || '{}') || {}; } catch { /* the defaults */ }
  return { order: o.order === 'file' ? 'file' : 'quickest', gpuOnly: o.gpuOnly === true };
}
/** Which blocks of an opened hand are folded to their one line, as kept
 *  between visits: `odds` the ODDS block, `why` the WHY blocks (all of them
 *  together, since a step has its own). Open unless the user folded them. */
export function readFold(text) {
  let o = {};
  try { o = JSON.parse(text || '{}') || {}; } catch { /* nothing folded */ }
  return { odds: o.odds === true, why: o.why === true };
}
/** The server level that takes the order and GPU only with a run. */
export const OPTS_LEVEL = 18;
/** The server level whose check keeps WHY with each decision after the flop:
 *  the user's action against every other choice (26 kept the bet against the
 *  check only, and nothing for a fold). */
export const WHY_LEVEL = 27;
/** The server level whose check keeps, with each decision after the flop,
 *  the user's equity and how often the other player folds to each bet: what
 *  ODDS in the opened hand shows beside the pot odds. */
export const ODDS_LEVEL = 28;
/** The server level whose WHY tells the same hand apart from better and
 *  weaker hands of its kind (AK against AK splits the pot). */
export const SAME_LEVEL = 30;
/** The server level whose WHY no longer counts a better hand's river raise
 *  as a fold in the Bluff line (`staleBluff` in hand_why.js). */
export const BLUFF_LEVEL = 31;

/** Seconds a running check still needs, or null while nothing says. With
 *  the flops sized up (`work`, the share of the work done) the clock goes by
 *  size, because the quickest-first order keeps the long solves for the end. */
export function secondsLeft(run) {
  if (!run || !(run.done > 0) || !(run.seconds > 0)) return null;
  if (run.work > 0) return run.seconds * (1 - Math.min(run.work, 1)) / run.work;
  return (run.total - run.done) * run.seconds / run.done;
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

/** About how long is left, in words. */
export function timeLeft(seconds) {
  if (!(seconds > 0)) return '';
  if (seconds < 90) return 'about a minute left';
  if (seconds < 3600 * 1.5) return `about ${Math.round(seconds / 60)} min left`;
  return `about ${(seconds / 3600).toFixed(1)} hours left`;
}

// ------------------------------------------------------------ ranges --

// The job as the server takes it: the two ranges written out.
function unpackJob(job, ranges, withLab = false) {
  const full = ref => {
    if (typeof ref !== 'string' || ref[0] !== '#') return ref;
    const [ix, add] = ref.slice(1).split('+');
    return (ranges[+ix] || '') + (add ? `,${add}` : '');
  };
  const { added, lab, ...rest } = job;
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

// ------------------------------------------------------------- colours --

const REDS = ['#e8484c', '#c24345', '#a23a3c', '#7c3134'];
/** One colour per action: fold blue, check / call green, bets and raises a
 *  ramp of reds by size, an all-in purple (as in the reports). */
function actionColors(actions) {
  let k = 0;
  return actions.map(a => {
    if (a.kind === 'fold') return '#4a78c8';
    if (a.kind === 'check' || a.kind === 'call') return '#5ca75f';
    if (a.kind === 'jam' || /all-?in/i.test(a.label || '')) return '#7d3ca3';
    return REDS[Math.min(k++, REDS.length - 1)];
  });
}

/** The user's own action as words in its action's colour: fold blue,
 *  check / call green, a bet or raise red, a bet or raise all-in purple. */
function youHtml(e, cls = '') {
  const act = e.allin && (e.a === 'bet' || e.a === 'raise') ? 'jam' : e.a;
  return `<span class="${cls}${cls ? ' ' : ''}mh-act ${act}">${esc(e.text)}</span>`;
}

const DOES = { fold: 'folds', check: 'checks', call: 'calls', bet: 'bets', raise: 'raises', jam: 'goes all-in' };
const WOULD = { fold: 'fold', check: 'check', call: 'call', bet: 'bet', raise: 'raise', jam: 'go all-in' };

/** "calls 92%": what the solve does most with the user's cards. */
function solveWords(d) {
  const mix = mixOf(d);
  if (!mix) {
    const best = bestAction(d, played(d));
    return best < 0 ? '' : `would ${WOULD[d.actions[best].kind] || 'play'}`;
  }
  const by = {};
  d.actions.forEach((a, i) => { by[a.kind] = (by[a.kind] || 0) + (mix[i] || 0); });
  const [kind, share] = Object.entries(by).sort((x, y) => y[1] - x[1])[0];
  const never = (mix[d.chosen] || 0) < 0.005;
  const did = d.actions[d.chosen].kind;
  // "never calls" says more than "folds 62%" when the user did what the solve never does
  if (never && did !== kind && share < 0.995) return `never ${DOES[did] || did}`;
  return `${DOES[kind] || kind} ${pc(share)}`;
}

// The bar of the solve's mix, the biggest action on the left.
function barHtml(d) {
  const mix = mixOf(d);
  if (!mix) return '<span class="mh-bar none"></span>';
  const colors = actionColors(d.actions);
  const parts = d.actions.map((_, i) => i).reverse()
    .filter(i => mix[i] > 0.004)
    .map(i => `<i style="width:${(mix[i] * 100).toFixed(1)}%;background:${colors[i]}"></i>`);
  return `<span class="mh-bar">${parts.join('')}</span>`;
}

// One row per action of a decision, the biggest last in the tree first:
// [label, your hand, all hands, gives up, colour, chosen, your hand's share].
function decisionRows(d) {
  const colors = actionColors(d.actions);
  const mix = mixOf(d);
  const best = bestAction(d, played(d));
  const top = best >= 0 ? d.evs[best] : null;
  return d.actions.map((a, i) => i).reverse().map(i => {
    const a = d.actions[i];
    const solved = i === d.chosen || d.freqs[i] >= played(d);
    const ev = d.evs?.[i];
    const gives = !solved || !Number.isFinite(ev) || top == null ? '—' : top - ev < NOISE_BB ? 'best' : inTheMix(d, i) ? '0.0 bb' : `${(top - ev).toFixed(1)} bb`;
    return [a.label + (i === d.chosen ? ' · you' : ''), mix ? pc(mix[i]) : '—', pc(d.freqs[i]), gives, colors[i], i === d.chosen, mix ? mix[i] || 0 : 0];
  });
}

// What has to be said about a decision's numbers, in sentences.
function decisionNotes(d) {
  const mix = mixOf(d);
  const notes = [];
  if (d.actions.filter((_, i) => inTheMix(d, i)).length > 1) notes.push('The solve mixes these actions with your hand, so none of them is a mistake.');
  if (d.actions.length === 1) notes.push('The solve had one play here: nobody leads into the player who bet last, as with the standard report sizes.');
  else if (!mix) notes.push('The solve does not get here with these cards, so it has no mix for them.');
  if (d.rough) notes.push('The solve never makes this play here, so what it costs is rough.');
  if (d.aside) notes.push('The solve hardly makes this play here. To price it, the flop was solved on with the play allowed.');
  if (!d.evs) notes.push('What each action is worth needs the newer GTOpen program: restart GTOpen.');
  return notes;
}

// The formatted tooltip of one decision: every action with how often the
// solve takes it (the user's cards, all hands) and what it gives up.
function decisionTip(hand, e) {
  const d = e.d;
  const where = `${STREET_NAME[d.street]}${e.facing > 0 ? `, ${num(e.facing)} bb to call` : ''}`;
  const rows = decisionRows(d);
  const side = sideWords(hand, e);
  const notes = [...(side ? [side.tip] : []), ...decisionNotes(d)];
  const text = [`${where} · pot ${num(e.potNow)} bb`, ...rows.map(r => `${r[0]}: your hand ${r[1]}, all hands ${r[2]}, gives up ${r[3]}`), ...notes].join('\n');
  const html = `<div class="rep-tip-heading"><b>${cards(hand.cards)} ${esc(where)}</b><span class="dim">pot ${num(e.potNow)} bb · how often the solve takes each action, and what it gives up with your hand</span></div>` +
    `<div class="mh-tip"><span></span><b>YOUR HAND</b><b>ALL HANDS</b><b>GIVES UP</b>` +
    rows.map(r => `<span class="${r[5] ? 'me' : ''}"><i class="rep-tip-swatch" style="background:${r[4]}"></i>${esc(r[0])}</span><span>${r[1]}</span><span>${r[2]}</span><span>${r[3]}</span>`).join('') +
    `</div>` + notes.map(n => `<div class="dim sr-tipnote">${esc(n)}</div>`).join('');
  return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-follow-pointer`;
}

// --------------------------------------------------------------- rows --

/** The tag of a hand whose flop was left out by GPU only. */
const TOO_BIG = 'too big for the GPU';

/**
 * One row per hand: the hand, its score, and its decisions in order with
 * what was said about each (`entries[i].d`, missing where nothing was
 * checked). Pure: the page and the session list both use it.
 */
export function rowsOf(doc, results, running = false) {
  return (doc.hands || []).map((hand, n) => {
    const pre = doc.pre?.[hand.id] || null;
    const job = doc.jobs?.[hand.id] || null;
    // a flop left out as too big for the graphics card is not solved yet:
    // the row says why, and CHECK THE REST tries it again
    const got = job ? results?.[hand.id] || null : null;
    const flop = got?.left ? null : got;
    const score = pre ? handScore(hand, pre, flop, doc.skips?.[hand.id]) : null;
    const entries = timeline(hand);
    const before = pre?.decisions || [], after = (flop?.ok && flop.decisions) || [];
    let i = 0, j = 0;
    for (const e of entries) e.d = (e.street === 'pre' ? before[i++] : after[j++]) || null;
    let worst = null;
    for (const e of entries) if (e.d && counted(e.d) > 0 && (!worst || counted(e.d) > counted(worst.d))) worst = e;
    let tag = score?.tag || null, why = score?.why || null;
    // typed in after the session was checked
    if (doc.pre && !pre) { tag = 'not checked yet'; why = 'This hand was typed in after the others were checked. CHECK THE NEW HANDS checks it.'; }
    if (score && job && !flop && !tag) {
      if (got?.left) {
        tag = TOO_BIG;
        why = `${got.error || 'This flop is too big for the graphics card.'} It was left out because GPU only is ticked. CHECK THE REST tries it again, which helps once other programs have let go of the card. Untick GPU only to solve it on the processor, which is slow.`;
      } else {
        tag = running ? 'flop being solved' : 'flop not solved yet';
        why = running ? 'This hand’s flop is waiting for its solve.' : 'The check stopped before this hand’s flop was solved. CHECK THE REST solves it.';
      }
    }
    const any = entries.some(e => e.d);
    return { n, hand, score, entries, worst, lost: score?.lost || 0, net: handNet(hand), tag, why, job, flop, any };
  });
}

/** What the session list shows for a session, kept in its document. */
export function summaryOf(doc, rows) {
  const first = doc.hands?.[0];
  const base = { hands: doc.hands?.length || 0, date: first?.date || '', bb: doc.bb || 0, ...(doc.title ? { title: doc.title, typed: true } : {}) };
  if (!doc.pre) return { ...base, checked: false };
  const sum = sessionSummary(rows.filter(r => r.score).map(r => r.score));
  const waiting = rows.filter(r => r.job && !r.flop).length;
  return { ...base, checked: true, lost: sum.lost, per100: sum.per100, counted: sum.checked + sum.partly, waiting };
}

// The game a check ran against, in a few words.
function gameInfo(game) {
  const cfg = game.config || {};
  const seats = cfg.positions?.length || 0;
  const ante = (+cfg.ante || 0) + (+cfg.bb_ante || 0);
  const models = (game.seats || []).some(s => s.profile || s.frozen);
  return {
    seats, positions: cfg.positions || [], stack: cfg.stack, ante, iteration: game.iteration, models,
    text: `${seats} seats, ${num(cfg.stack)} bb${ante ? `, ante ${num(ante)}` : ''}`,
  };
}

/** A plain sentence for something that went wrong. */
function plain(e) {
  if (e?.plain) return e.message;
  if (e?.status === 0) return 'GTOpen is not answering. Is it still running?';
  if (e?.status === 404 || e?.status === 405) return 'This needs the newer GTOpen program: close GTOpen, start it again, then refresh this page.';
  const text = String(e?.message || e || 'something went wrong');
  return text.replace(/^\d{3} — /, '');
}
const say = text => Object.assign(new Error(text), { plain: true });

const OPTS_KEY = 'gtopen-hands-opts';
const FOLD_KEY = 'gtopen-hands-fold';

export function initMyHands({ els, toast, openHand, namesLab = () => false }) {
  const store = typeof localStorage === 'undefined' ? null : localStorage;
  const S = {
    sessions: [], name: null, doc: null, results: {}, rows: [],
    sort: { key: 'lost', dir: -1 }, open: null, all: false,
    filter: emptyFilter(), pop: null, counts: null, kept: null,
    // the view under the filters ('hands' the list, 'leaks', 'stats' you
    // against the solve, 'chart' the preflop chart, 'time' over time), how the leaks are grouped and sorted, and the leak
    // or stat whose hands the list shows
    view: 'hands', group: 'spot', lsort: { key: 'lost', dir: -1 }, lall: false, leak: null,
    // the preflop chart's spot (a key of CHART_SPOTS; null: the first that
    // came up) and, against an open, the seat that opened ('' any)
    cspot: null, cvs: '',
    // over time: the span of a bar ('sitting', 'week', 'month'; null: the
    // widest that gives three bars)
    tby: null,
    game: undefined, gameWhy: '', run: null, note: '', old: false, addNote: '',
    opts: readOpts(store?.getItem(OPTS_KEY)), level: 0,
    // the blocks of an opened hand the user folded to one line
    fold: readFold(store?.getItem(FOLD_KEY)),
  };
  const keepFold = () => { try { store?.setItem(FOLD_KEY, JSON.stringify(S.fold)); } catch { /* kept for this visit only */ } };
  const keepOpts = () => { try { store?.setItem(OPTS_KEY, JSON.stringify(S.opts)); } catch { /* kept for this visit only */ } };
  // an older GTOpen program takes no order and no GPU only: the choice is not shown
  const canChoose = () => S.level >= OPTS_LEVEL;
  let stopAsked = false;

  // ---------------------------------------------------------- sessions --

  // a phone gets the upright table (hand_table.js)
  const phone = matchMedia(PHONE);
  phone.addEventListener('change', () => { if (S.open != null) render(); });

  /** What a session is called on the page. */
  const titleOf = name => S.sessions.find(s => s.name === name)?.summary?.title || (S.doc?.name === name && S.doc.title) || name;

  async function loadSessions() {
    try {
      S.sessions = (await api.handsList()).sessions || [];
      S.old = false;
    } catch (e) {
      S.old = e?.status === 404 || e?.status === 405;
      S.sessions = [];
    }
    renderSide();
  }

  async function select(name) {
    S.name = name; S.doc = null; S.results = {}; S.rows = []; S.open = null; S.step = null; S.all = false; S.note = '';
    S.filter = emptyFilter(); S.pop = null; S.leak = null; S.lall = false; S.cspot = null; S.cvs = ''; S.tby = null;
    renderSide(); render();
    if (!name) return;
    try {
      const got = await api.handsGet(name);
      if (S.name !== name) return;
      S.doc = got.doc; S.results = got.results || {};
      rebuild();
    } catch (e) { S.note = plain(e); }
    render();
    refreshGame();
  }

  const runningHere = () => !!S.run && S.run.name === S.name;
  function rebuild() {
    S.rows = S.doc ? rowsOf(S.doc, S.results, runningHere()) : [];
    S.counts = null;
  }

  // The game open in the Preflop Lab, for the line beside CHECK.
  async function refreshGame() {
    try {
      const game = await api.pfSession();
      if (game.state === 'running') { S.game = null; S.gameWhy = 'The Preflop Lab is solving. Hands can be checked when it has stopped.'; }
      else if (!(game.iteration > 0)) { S.game = null; S.gameWhy = 'The game in the Preflop Lab is not solved yet. Solve it there, then check the hands.'; }
      else { S.game = gameInfo(game); S.gameWhy = ''; }
    } catch (e) {
      S.game = null;
      S.gameWhy = e?.status === 400 ? 'No game is open in the Preflop Lab. Open or solve the game you play there, then check the hands.' : plain(e);
    }
    renderRun();
  }

  // ------------------------------------------------------------ import --

  async function addFiles(files) {
    const list = [...(files || [])];
    if (!list.length) return;
    S.addNote = 'Reading…'; renderSide();
    try {
      const all = [], seen = new Set();
      const out = { skipped: 0, left: { bomb: 0, other: 0 } };
      for (const file of list) {
        const read = readHistory(await file.text());
        out.skipped += read.skipped;
        out.left.bomb += read.left.bomb;
        out.left.other += read.left.other;
        for (const h of read.hands) if (!seen.has(h.id)) { seen.add(h.id); all.push(h); }
      }
      if (!all.length) throw say(leftOutText(out) ? `No hands to check in that file. ${leftOutText(out)}` : 'No hands found in that file. My Hands reads the hand history text that poker sites write.');
      if (!all.some(h => h.cards.length === 2)) throw say('The file has hands, but none shows your own cards, so there is nothing to check.');
      // a hand another session holds is not taken twice: a newer export of the
      // same table brings only its new hands, and no flop is solved again
      await loadSessions();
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
        endings += n;
        ended.push(name);
      }
      const ends = endsText(endings, ended);
      if (ended.includes(S.name)) render();
      const again = ends && !hands.length ? `Nothing new in that file. ${ends}` : [repeatsText(repeats, names, !hands.length), ends].filter(Boolean).join(' ');
      if (!hands.length) throw say(again);
      // named by the stakes most of the hands were played at, and their days
      const bb = usualBb(hands);
      const day = daysText(hands.map(h => h.date)) || dayText(new Date().toISOString());
      let name = cleanName(`${stakesLabel(bb) || 'Hands'} ${day}`);
      const taken = new Set(S.sessions.map(s => s.name));
      for (let k = 2; taken.has(name); k++) name = cleanName(`${stakesLabel(bb) || 'Hands'} ${day} ${k}`);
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
  async function saveTyped({ hand, session, title, live, check: now, replaces }) {
    let name = session, doc;
    if (name) {
      // the check writes the session back when it has walked its hands before the flop
      if (S.run?.phase === 'pre' && S.run.name === name) throw say('This session is being checked. Try again in a moment.');
      const was = S.name === name && S.doc ? S.doc : (await api.handsGet(name)).doc;
      // a copy: a save that fails must leave nothing behind
      doc = { ...was, hands: [...was.hands] };
      for (const k of ['pre', 'skips', 'jobs']) if (was[k]) doc[k] = { ...was[k] };
      const at = replaces ? doc.hands.findIndex(h => h.id === replaces) : -1;
      if (at >= 0) { doc.hands[at] = hand; dropChecked(doc, replaces); } else doc.hands.push(hand);
    } else {
      const base = cleanName(title.replace(/\//g, '-')) || 'Live hands', taken = new Set(S.sessions.map(s => s.name));
      name = base;
      let k = 2;
      for (; taken.has(name); k++) name = cleanName(`${base} ${k}`);
      doc = { v: 1, name, title: k > 2 ? `${title} (${k - 1})` : title, file: '', added: new Date().toISOString(), bb: hand.bb, hands: [hand] };
    }
    doc.live = live;
    doc.summary = summaryOf(doc, rowsOf(doc, S.name === name ? S.results : {}, false));
    try { await api.handsSave(name, doc, !session); } catch (e) { throw say(plain(e)); }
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
    const doc = S.doc, i = doc?.hands.findIndex(h => h.id === id);
    if (S.run || !(i >= 0) || !doc.hands[i].typed) return;
    if (doc.hands.length === 1) return void remove(S.name);
    if (!confirm('Delete this hand?\n\nThe hand and what was checked of it are removed from GTOpen.')) return;
    doc.hands.splice(i, 1);
    dropChecked(doc, id);
    S.open = null; S.step = null;
    rebuild();
    doc.summary = summaryOf(doc, S.rows);
    try { await api.handsSave(S.name, doc, false); } catch (e) { toast(plain(e), true); }
    await loadSessions();
    render();
  }
  function openLive(edit = null) {
    els.main.classList.add('hidden');
    live.open(edit);
    refreshGame();
  }
  const live = initLivePage({
    root: els.live, dayText,
    save: saveTyped,
    sessions: () => S.sessions.filter(s => s.summary?.typed).map(s => ({ name: s.name, title: titleOf(s.name) })),
    // what CHECK THIS HAND would run against, or why it cannot run now
    status: hand => {
      const warn = text => ({ ok: false, text, html: `<span class="warn">${esc(text)}</span>` });
      if (S.run) return warn('Other hands are being checked. Save this one and check it when that has ended.');
      if (!S.game) return S.gameWhy ? warn(S.gameWhy) : { ok: false, text: 'Looking at the game in the Preflop Lab…', html: 'Looking at the game in the Preflop Lab…' };
      const fit = hand ? gameFit(hand, S.game) : { ok: true };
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
   *  ids are, so each is read once per drop (the open one is at hand); one
   *  that cannot be read shuts nothing out. The list is newest first, and
   *  going from the other end names a hand two sessions share by the older. */
  async function sessionDocs() {
    const docs = [];
    for (const s of [...S.sessions].reverse()) {
      const doc = s.name === S.name && S.doc ? S.doc : (await api.handsGet(s.name).catch(() => null))?.doc;
      if (doc) docs.push([s.name, doc]);
    }
    return docs;
  }

  async function remove(name) {
    if (!confirm(`Delete “${titleOf(name)}”?\n\nThe hands and what was checked are removed from GTOpen.${S.sessions.find(x => x.name === name)?.summary?.typed ? '' : ' Your hand history file is not touched.'}`)) return;
    try {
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
    const now = gameInfo(game), was = doc.game || {};
    if (now.text !== was.text || (now.positions || []).join() !== (was.positions || []).join()) return 0;
    const cfg = game.config;
    const memo = fn => { const kept = new Map(); return path => { const k = path.join(','); if (!kept.has(k)) kept.set(k, fn(path)); return kept.get(k); }; };
    const io = {
      node: memo(path => api.pfNode(path).then(v => ({ ...v, history: null, model_evidence: null }))),
      evs: memo(() => Promise.resolve(null)),
    };
    const exportAt = memo(path => api.pfExport(path).catch(() => null));
    const ranges = doc.ranges || (doc.ranges = []);
    const where = new Map(ranges.map((text, i) => [text, i]));
    const keep = text => { if (!where.has(text)) { where.set(text, ranges.length); ranges.push(text); } return where.get(text); };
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
    const name = S.name, doc = S.doc;
    stopAsked = false;
    S.note = '';
    const fresh = doc.hands.filter(h => !doc.pre?.[h.id]);
    S.run = { name, phase: 'pre', done: 0, total: (mode === 'new' ? fresh : doc.hands).length, own: true };
    render();
    // with hands added to a checked session, the flops of those hands alone
    let only = null;
    try {
      if (mode !== 'rest') {
        const game = await api.pfSession().catch(e => { throw e?.status === 400 ? say('No game is open in the Preflop Lab. Open or solve the game you play there first.') : e; });
        if (game.state === 'running') throw say('The Preflop Lab is solving. Check the hands when it has stopped.');
        if (!(game.iteration > 0)) throw say('The game in the Preflop Lab is not solved yet. Solve it there first.');
        const cfg = game.config, info = gameInfo(game);
        const adds = mode === 'new' && !!doc.pre && doc.game?.text === info.text && String(doc.game?.positions) === String(info.positions);
        const hands = adds ? fresh : doc.hands;
        if (adds) only = new Set(fresh.map(h => h.id));
        S.run.total = hands.length;
        const memo = fn => { const kept = new Map(); return path => { const k = path.join(','); if (!kept.has(k)) kept.set(k, fn(path)); return kept.get(k); }; };
        let noEvs = false;
        const io = {
          node: memo(path => api.pfNode(path).then(v => ({ ...v, history: null, model_evidence: null }))),
          // an older server has no values per action: the mix is still shown
          evs: memo(path => api.pfActionEvs(path).catch(e => { if (e?.status === 404 || e?.status === 405) { noEvs = true; return null; } throw e; })),
        };
        const exportAt = memo(path => api.pfExport(path));
        const old = k => (adds ? doc[k] : null);
        const pre = { ...old('pre') }, skips = { ...old('skips') }, jobs = { ...old('jobs') };
        const ranges = [...(old('ranges') || [])], where = new Map(ranges.map((text, i) => [text, i]));
        const keep = text => { if (!where.has(text)) { where.set(text, ranges.length); ranges.push(text); } return where.get(text); };
        for (const [i, hand] of hands.entries()) {
          if (stopAsked) throw say('Stopped. Nothing was changed.');
          const w = await walkPreflop(hand, cfg, io);
          pre[hand.id] = { decisions: w.decisions, cut: w.cut, end: w.end };
          // a flop the user was in: a job for the worker, or why there is none
          if (!w.cut && w.end.kind !== 'folded' && hand.board.length >= 3) {
            let job;
            try {
              const exp = w.end.two ? await exportAt(w.path) : null;
              job = flopJob(hand, exp, { held: w.end.held, offset: cfg.positions.length - hand.n });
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
        Object.assign(doc, { game: info, pre, skips, jobs, ranges, noEvs });
        if (!adds) S.results = {};
        rebuild();
        doc.summary = summaryOf(doc, S.rows);
        await api.handsSave(name, doc, !adds);
      }
      // not solved yet, or left out as too big for the card the last time
      const todo = Object.values(doc.jobs || {}).filter(j => (!S.results[j.id] || S.results[j.id].left) && (!only || only.has(j.id)));
      if (!todo.length) { S.run = null; await finish(name); return; }
      // the server takes 5,000 flops a run; CHECK THE REST goes on with the others
      const now = todo.slice(0, 5000);
      // a session checked before SHARE SOLVES was on names no Lab export yet
      if (namesLab() && now.some(j => !j.lab)) {
        const named = await nameLab(doc, now.filter(j => !j.lab)).catch(() => 0);
        if (stopAsked) throw say('Stopped. Nothing was changed.');
        if (named) await api.handsSave(name, doc).catch(() => {});
      }
      await api.handsRun(name, now.map(j => unpackJob(j, doc.ranges || [], namesLab())),
        canChoose() ? { order: S.opts.order, gpu_only: S.opts.gpuOnly } : {});
      S.run = { name, phase: 'flop', done: 0, total: now.length, seconds: 0, seen: 0, since: Date.now(), own: true };
      rebuild(); render(); renderSide();
      poll();
    } catch (e) {
      S.run = null;
      S.note = plain(e);
      rebuild(); render(); renderSide();
    }
  }

  /** WHY for one hand that was checked before the check kept it: its flop
   *  is solved again, alone, and the result takes the old one's place. It is
   *  not offered to SHARE SOLVES a second time (no Lab export named). */
  async function whyOne(id) {
    const job = S.doc?.jobs?.[id];
    if (S.run || !job) return;
    const name = S.name;
    stopAsked = false;
    S.note = '';
    try {
      await api.handsRun(name, [unpackJob(job, S.doc.ranges || [], false)], canChoose() ? { order: 'file', gpu_only: S.opts.gpuOnly } : {});
      S.run = { name, phase: 'flop', done: 0, total: 1, seconds: 0, seen: 0, since: Date.now(), own: true, one: id };
      rebuild(); render(); renderSide();
      poll();
    } catch (e) {
      S.note = plain(e);
      render();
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
        Object.assign(run, { done: st.done, total: st.total, seconds: st.seconds, hand: st.hand, ...runBits(st) });
        if (run.sizing) run.seen = 0;
        run.marks = run.sizing ? [] : notePace(run.marks, st.done, st.seconds);
        // the list fills in while the flops are solved (the worker saves every few hands)
        if (S.name === run.name && !run.sizing && st.done >= run.seen + 4) {
          run.seen = st.done;
          try { S.results = (await api.handsGet(run.name, true)).results || {}; rebuild(); renderList(); } catch { /* next round */ }
        }
        renderRun();
        poll();
        return;
      }
      S.run = null;
      if (st.error && st.name === run.name) S.note = st.error;
      await finish(run.name, run.own);
    }, 1500);
  }

  // A check that is running and that this page did not start (the page was
  // refreshed, another window started it, or a second GTOpen program on this
  // PC did: the server tells of that one too): follow it.
  // what the server says beyond the count: sizing the flops up first, flops
  // left out so far, the share of the work done
  const runBits = st => ({ sizing: st.phase === 'sizing', left: st.left || 0, work: st.work || 0 });
  function attach(st) {
    S.run = { name: st.name, phase: 'flop', done: st.done, total: st.total, seconds: st.seconds, hand: st.hand, seen: st.done, since: Date.now(), ...runBits(st) };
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
  // A check this page only followed may have been started from a newer copy
  // of the session (CHECK AGAIN in another window), so the session is read
  // again before anything is written back.
  async function finish(name, own = true) {
    try {
      const here = S.name === name && own;
      const got = here ? { doc: S.doc, results: (await api.handsGet(name, true)).results || {} } : await api.handsGet(name);
      got.results = got.results || {};
      const rows = rowsOf(got.doc, got.results, false);
      got.doc.summary = summaryOf(got.doc, rows);
      await api.handsSave(name, got.doc, false);
      if (S.name === name) { S.doc = got.doc; S.results = got.results; S.rows = rows; }
    } catch (e) { if (S.name === name) S.note = plain(e); }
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
      const busy = S.run?.name === s.name;
      const line = busy ? `<span class="mh-live"></span>${esc(busyText(S.run).replace('checking hands · ', 'checking · '))}`
        : esc(!m.checked ? 'not checked yet'
          : `${num(m.per100)} bb per 100 lost${m.waiting ? ` · ${m.waiting} flop${m.waiting === 1 ? '' : 's'} to solve` : ''}`);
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
  const verdictOf = e => (!e?.d || !Number.isFinite(e.d.loss) ? '' : lossClass(counted(e.d)));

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
    if (f.end) return { say: endPanel(h, f), under: '' };
    const e = f.mine >= 0 ? r.entries[f.mine] : null;
    const what = `${esc(stepWords(h, f))}${f.deal && f.board.length ? ` ${cards(f.board.slice(f.street === 0 ? 0 : -1))}` : ''}`;
    // the verdict sits on the line of the action it is about
    const head = v => `<div class="k">${STREET_NAME[f.street].toUpperCase()}</div><div class="wv"><span class="w">${what}</span>${v || ''}</div>`;
    const note = n => (n ? `<div class="dim sm-note">${esc(n)}</div>` : '');
    if (!e) return { say: head() + note(f.deal && f.street === 'pre' ? 'Step through the hand with the arrows. The bigger dots are your decisions: green as the solve, yellow a small loss, red a mistake.' : ''), under: '' };
    if (!e.d) return { say: head(`<span class="v none">NOT CHECKED</span>`) + note(r.why || 'The check has not reached this decision.'), under: '' };
    const d = e.d, cls = verdictOf(e), loss = counted(d);
    const verdict = cls === 'ok' ? 'AS THE SOLVE' : `${cls === 'bg' ? 'MISTAKE' : 'SMALL MISTAKE'} · LOST ${d.rough ? '~' : ''}${bbText(loss)} bb`;
    const rows = decisionRows(d).map(x =>
      `<span class="a${x[5] ? ' me' : ''}"><i class="rep-tip-swatch" style="background:${x[4]}"></i>${esc(x[0])}</span>` +
      `<span class="mh-bar"><i style="width:${(x[6] * 100).toFixed(1)}%;background:${x[4]}"></i></span><span class="n">${x[1]}</span><span class="n${x[5] && cls !== 'ok' ? ' ' + cls : ''}">${x[3]}</span>`).join('');
    const odds = oddsOf(h, f.mine, d);
    // the other player still in the hand: the WHY lines' hands are theirs
    const other = h.seats.findIndex((seat, i) => i !== h.hero && f.live[i]);
    const whys = decisionWhys(d, h.cards).map(w => whyBlock(w, h.seats[other]?.pos || 'the other player')).join('');
    return {
      say: head(`<span class="v ${cls}">${verdict}</span>`) +
        `<div class="dim sm-note">pot ${num(e.potNow)} bb${e.facing > 0 ? ` · ${num(e.facing)} bb to call` : ''}${sideHtml(h, e)}</div>` +
        `<div class="acts" ${decisionTip(h, e)}><b>THE SOLVE WITH ${cards(h.cards)}</b><b></b><b></b><b>GIVES UP</b>${rows}</div>` +
        decisionNotes(d).map(note).join('') + (odds ? oddsBlock(odds, h) : '') +
        note(oddsNote(d, odds, { canAdd: S.level >= ODDS_LEVEL, whyToo: lacksWhy(d) && S.level >= WHY_LEVEL })) + note(whyNote(d, S.level >= WHY_LEVEL)) +
        note(bluffNote(d, h.cards, S.level >= BLUFF_LEVEL)),
      under: whys ? `<div class="mh-whys">${whys}</div>` : '',
    };
  }

  // A bet the user had too few chips to call in full: the pot and the call
  // beside this are counted as far as they could call it, and a few words say
  // where the rest went (the sentence behind them on a "?").
  function sideHtml(h, e) {
    const w = sideWords(h, e);
    return w ? ` · ${esc(w.text)} <button type="button" class="info-dot" aria-label="Why the pot and the call are smaller than the bet" data-tip="${esc(w.tip)}">?</button>` : '';
  }

  // The sums of a decision, one row each: the name, the number, a bar with
  // a line at what the number is read against, and the sum written out.
  function oddsBlock(o, h) {
    // the user's cards in their suit colours, as everywhere on the page
    const text = t => (o.held ? esc(t).split(esc(o.held)).join(cards(h.cards)) : esc(t));
    const at = x => `${(Math.max(0, Math.min(1, x)) * 100).toFixed(1)}%`;
    // three sums in one block: the call (closed by its net row), MDF, the
    // bluffs. A line parts one from the next.
    const part = r => (r.key === 'mdf' ? 'mdf' : r.key === 'bluff' ? 'bluff' : 'call');
    const rows = o.rows.map((r, i) => {
      const cls = r.key === 'net' ? ' net' : '';
      const sep = i > 0 && part(r) !== part(o.rows[i - 1]) ? '<span class="sep"></span>' : '';
      const bar = r.key === 'net' ? '' : `<span class="bar${r.over === true ? ' over' : ''}">${r.fill != null ? `<i style="width:${at(r.fill)}"></i>` : ''}${r.mark != null ? `<u style="left:${at(r.mark)}"></u>` : ''}</span>`;
      return `${sep}<span class="l${cls}" data-tip="${esc(r.tip)}">${esc(r.label)}</span><span class="n${cls}">${esc(r.value)}</span>${bar}<span class="t${cls}">${text(r.text)}</span>`;
    }).join('');
    const tip = 'The sums behind this decision, with the hand’s own amounts: what a call costs against what your cards are worth, how much of your range has to continue, and how often a bluff has to get a fold. The line on a bar is the number the bar has to reach.';
    return blockHtml('odds', 'ODDS', tip, esc(o.head), '', o.rows.map(r => [r.label, r.value]), `<div class="rows">${rows}</div>`);
  }

  // A block of the opened hand (ODDS, a WHY): a band with its name on a tag
  // and what it is about, the rows under it. A click on the band folds the
  // block to the band alone, which then carries the block's main numbers
  // (`sums`: pairs of a name and a number); it stays folded from step to
  // step and hand to hand until it is clicked again (S.fold).
  function blockHtml(kind, name, tip, about, pill, sums, body) {
    const shut = S.fold[kind];
    const short = shut ? sums.map(([l, v]) => `<span class="s"><em>${esc(l)}</em> ${esc(v)}</span>`).join('') : '';
    return `<div class="mh-why${kind === 'odds' ? ' mh-odds' : ''}${shut ? ' shut' : ''}">` +
      `<button type="button" class="bh" data-act="fold" data-v="${kind}" aria-expanded="${!shut}">` +
      `<span class="cv" data-tip="${shut ? `Show ${name} in full.` : `Fold ${name} to one line. It stays folded until you open it again.`}">${shut ? '▸' : '▾'}</span>` +
      `<b data-tip="${esc(tip)}">${name}</b><span class="ab">${about}</span>${short ? `<span class="sum">${short}</span>` : ''}${pill ? `<i>${esc(pill)}</i>` : ''}</button>` +
      (shut ? '' : body) + `</div>`;
  }

  const signed = x => `${x > 0 ? '+' : x < 0 ? '−' : ''}${Math.abs(x).toFixed(2)}`;

  // The tip of one WHY line: which of the other player's hands the line
  // means (whoOf in hand_who.js). A small chart of their range with the
  // hands of the line lit, and beside it the kinds of hand, the ones with a
  // draw apart from those without: what each brings, how much of the range
  // it is, and how many of that kind give the reply the line is about.
  // `who`: the other player's seat name.
  function whoTip(w, r, who) {
    const m = r.from;
    if (!m) {
      // a hand checked before the hands of a line were kept
      return S.level >= WHO_LEVEL
        ? 'data-tip="Which hands this line means was not kept when this hand was checked. Press WHICH HANDS under the hand to work it out." data-tip-click' : '';
    }
    const color = r.amount > 0 ? WHY_COLORS[r.part] : '#8a8a8a';
    const about = whoAbout(r.part, { who, base: w.verbs.base, closes: w.closes, reply: m.reply });
    const share = `${sharePct(m.share)} of ${who}’s range here`;
    const cols = m.reply ? 4 : 3;
    const line = (x, name, sub) => [name, bbSigned(x.amount), sharePct(x.share), ...(m.reply ? [oftenPct(x.often)] : [])]
      .map(v => `<span${sub ? ' class="sub"' : ''}>${esc(v)}</span>`).join('');
    const lines = m.rows.map(x => line(x, x.name, false) + x.subs.map(y => line(y, y.name, true)).join('')).join('') +
      (m.rest ? line({ ...m.rest, often: null }, m.rest.kinds === 1 ? 'One more kind of hand' : `${m.rest.kinds} more kinds of hand`, false) : '');
    const head = ['', r.amount > 0 ? 'GAIN, BB' : 'COST, BB', `OF ${who.toUpperCase()}’S RANGE`, ...(m.reply ? [m.reply.toUpperCase()] : [])].map(t => `<b>${esc(t)}</b>`).join('');
    const chart = m.cells.map(c => (c.held > 0
      ? `<i style="--h:${Math.round(14 + 86 * c.tall)};--w:${Math.round(100 * c.part / c.held)}">${c.label}</i>`
      : `<i class="no">${c.label}</i>`)).join('');
    const html = `<div class="rep-tip-heading"><b><i class="rep-tip-swatch" style="background:${color}"></i>${esc(r.label)} ${signed(r.amount)} bb</b>` +
      `<span class="dim">${esc(about)} · ${esc(share)}</span></div>` +
      `<div class="mh-who" style="--c:${color}"><div class="g">${chart}</div>` +
      `<div><div class="k c${cols}">${head}${lines}</div>` +
      `<div class="dim key"><span><i class="in"></i>in ${esc(who)}’s range (taller: more of it)</span><span><i class="on"></i>in this line (wider: more of that hand)</span></div></div></div>`;
    const text = [`${r.label} ${signed(r.amount)} bb: ${about}, ${share}`,
      ...m.rows.flatMap(x => [x, ...x.subs.map(y => ({ ...y, name: `  ${y.name}` }))])
        .map(x => `${x.name}: ${bbSigned(x.amount)} bb, ${sharePct(x.share)} of the range${m.reply && x.often != null ? `, ${oftenPct(x.often)} of them ${replyVerb(m.reply)}` : ''}`)].join('\n');
    return `data-tip="${esc(text)}" data-tip-html="${esc(html)}" data-tip-click`;
  }

  // One comparison: what the louder of two actions gains and costs the user's
  // own cards, compared with the other.
  function whyBlock(w, who) {
    const rows = w.rows.map(r =>
      `<span class="wr" ${whoTip(w, r, who)}><span class="l">${esc(r.label)}</span><span class="n${r.amount > 0 ? '' : ' cost'}">${signed(r.amount)}</span>` +
      `<span class="bar"><i style="width:${(r.width * 100).toFixed(0)}%;background:${r.amount > 0 ? WHY_COLORS[r.part] : WHY_COST}"></i></span>` +
      `<span class="t">${esc(r.text)}</span></span>`).join('');
    const tip = `What the ${w.verbs.act} gains and what it costs with your cards, in bb, against everything the other player holds here. The parts add up to the ${w.verbs.act}’s value less the ${w.verbs.base}’s. The same split as WHY in Browse.`;
    const net = `${w.verbs.act} − ${w.verbs.base}`;
    return blockHtml('why', 'WHY', tip, esc(w.head), w.type || '', rows ? [[net, signed(w.net)]] : [],
      rows ? `<div class="rows">${rows}<span class="sep"></span><span class="l net">${net}</span><span class="n net">${signed(w.net)}</span><span class="t net">${esc(w.foot)}</span></div>`
        : `<div class="dim sm-note">${esc(w.foot)}</div>`);
  }

  // The last step: who took the pot, the cards that were shown, what the user made.
  function endPanel(h, f) {
    const w = endWords(h, f);
    const rows = w.lines.map(x =>
      `<span class="a${x.me ? ' me' : ''}">${esc(x.name)}</span><span>${x.cards ? cards(x.cards) : '<span class="dim">did not show</span>'}</span>` +
      `<span class="dim">${esc(x.rank)}</span><span class="n">${x.won > 0 ? `wins ${num(x.won)}` : x.out > 0 ? `cashed out ${num(x.out)}` : ''}</span>`).join('');
    const boards = w.boards.map((b, k) =>
      `<span class="dim">Board ${k + 1}</span><span>${cards(b.board)}</span><span>${b.who ? `${esc(b.who)}${b.rank ? ` <span class="dim">${esc(b.rank)}</span>` : ''}` : ''}</span>`).join('');
    const out = w.lines.some(x => x.out > 0);
    return `<div class="k">${esc(w.head.toUpperCase())}</div><div class="wv"><span class="w">${esc(w.title)}</span>` +
      (w.net ? `<span class="v none" data-tip="What this hand did to your stack: what you took from the pot less what you put in.">YOUR RESULT · ${esc(w.net.toUpperCase())}</span>` : '') + `</div>` +
      (rows ? `<div class="ends">${rows}</div>` : '') +
      (boards ? `<div class="ends runs">${boards}</div>` : '') +
      `<div class="dim sm-note">pot ${num(f.pot)} bb${w.rake ? ` · ${num(w.rake)} bb of it went to rake and fees` : ''}` +
      `${out ? ' · a cash-out is paid by the site, not from the pot' : ''}</div>`;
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
      ? `<div class="dim sm-note">${r.hand.typed ? NO_END_TYPED : NO_END}</div>` : '';
    // Only this step's words and blocks are there: the arrows are over them,
    // under the table, so nothing has to keep room for the longer steps, and
    // the table of streets comes right under what the step shows.
    const p = replayPanel(r, f);
    return `<div class="mh-replay" data-at="${at}" data-frames="${frames.length}">` +
      `<div class="top"><div class="mh-left">${tableOf(r, f, uncalled(frames, at))}${replayStrip(r, frames, at)}</div>` +
      `<div class="mh-say">${p.say}${more}</div>${p.under ? `<div class="mh-under">${p.under}</div>` : ''}</div></div>`;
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
    cell.querySelector(`${kind === 'odds' ? '.mh-say' : '.mh-under'} [data-act="fold"][data-v="${kind}"]`)?.focus();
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
    const notes = [r.why, ...gameNotes(h, S.doc.game ? { ante: S.doc.game.ante, stack: S.doc.game.stack } : null).map(n => `This hand was ${n}.`)].filter(Boolean);
    return `<div class="mh-open">${h.cards.length === 2 ? replayHtml(r) : ''}` +
      `<div class="hd"><span>STREET</span><span>WHAT HAPPENED</span><span>YOU</span><span>THE SOLVE WITH YOUR HAND</span><span class="r">LOST, BB</span></div>` +
      (lines || `<div class="st"><span class="n"></span><span class="a dim">You had no decision in this hand.</span></div>`) +
      `<div class="ft">${at ? `<button type="button" class="btn primary sm" data-act="browse" data-id="${esc(h.id)}" data-tip="Builds this hand’s flop in Setup, solves it again and opens Browse at your ${STREET_NAME[at.street].toLowerCase()} decision with your hand picked. Bet sizing gets the sizes the hand was played with and common sizes beside them, as many as your machine has room for. It replaces the spot that is open in Browse.">OPEN IN BROWSE</button>` : ''}` +
      whyButton(r, post) + (h.typed ? `<button type="button" class="btn sm" data-act="tedit" data-id="${esc(h.id)}" ${S.run ? 'disabled' : ''} data-tip="Opens the hand as you typed it in, to change any part of it. It is then checked again.">CHANGE THIS HAND</button>` +
        `<button type="button" class="btn sm" data-act="tdel" data-id="${esc(h.id)}" ${S.run ? 'disabled' : ''} data-tip="Takes this hand out of the session.">DELETE</button>` : '') + `<span>${notes.map(esc).join(' ')}</span></div></div>`;
  }

  // A hand checked before the check kept WHY for every choice: a button that
  // solves its flop again, this hand alone, so its decisions get their WHY.
  // The same button brings a hand checked before the check kept the equity
  // and the other player's folds its ODDS (it reads ODDS when only they lack).
  function whyButton(r, post) {
    const why = S.level >= WHY_LEVEL && post.some(e => lacksWhy(e.d));
    const odds = S.level >= ODDS_LEVEL && post.some(e => lacksOdds(e.d));
    // its WHY calls the same hand a better one: checking it again puts that right
    const words = !why && S.level >= SAME_LEVEL && post.some(e => namesOld(e.d, r.hand.cards));
    // a river Bluff line from before a raise was told from a fold: the same
    const stale = !why && S.level >= BLUFF_LEVEL && post.some(e => staleBluff(e.d, r.hand.cards));
    const who = S.level >= WHO_LEVEL && post.some(e => lacksWho(e.d));
    if (!r.job || !(why || odds || words || stale || who)) return '';
    const mine = S.run?.one === r.hand.id;
    if (words || stale) {
      const tip = stale
        ? 'This hand was checked before GTOpen 1.56.2, which could count a better hand’s raise on the river as a fold in the Bluff line. This solves its flop again, which takes as long as one flop of a check, and works WHY out again.'
        : 'This hand was checked before WHY told the same hand apart from better hands of its kind, so a line here can call the same hand better than yours (A K is not behind another A K, they split the pot). This solves its flop again, which takes as long as one flop of a check, and puts the words right.';
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. WHY for this hand can be worked out again when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} data-tip="${tip}">` +
        `${mine ? 'WORKING OUT WHY…' : 'WHY'}</button></span>`;
    }
    if (!why && !odds) {
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. This can be worked out when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
        `data-tip="This hand was checked before GTOpen kept which hands each line of WHY means. This solves its flop again, which takes as long as one flop of a check. After that, pointing at a WHY line shows a chart of the other player’s hands it is about, with how much of their range they are.">` +
        `${mine ? 'WORKING IT OUT…' : 'WHICH HANDS'}</button></span>`;
    }
    if (!why) {
      return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. This hand’s odds can be worked out when that ends."' : ''}>` +
        `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
        `data-tip="This hand was checked before GTOpen kept your equity at each decision. This solves its flop again, which takes as long as one flop of a check, and adds your equity and EQR beside the pot odds, and how often the other player folds to a bluff.">` +
        `${mine ? 'WORKING OUT THE ODDS…' : 'ODDS'}</button></span>`;
    }
    return `<span ${S.run && !mine ? 'data-tip="Hands are being checked. WHY for this hand can be worked out when that ends."' : ''}>` +
      `<button type="button" class="btn sm" data-act="why" data-id="${esc(r.hand.id)}" ${S.run ? 'disabled' : ''} ` +
      `data-tip="This hand was checked before GTOpen kept WHY for every choice. This solves its flop again, which takes as long as one flop of a check, and adds WHY to your decisions after the flop: your action compared with each other choice, folds too, and why the solve’s best action beats yours where you lost chips. It also adds your equity and EQR to ODDS.">` +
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
      ? `<span class="dim" data-tip="${esc(h.typed ? NO_END_TYPED : h.end ? 'The file does not say who took this pot.' : NO_END)}">—</span>`
      : Math.abs(r.net) < 0.05 ? '<span class="dim">0.0</span>' : netText(r.net);
    // where the hand sits in the file, and when it was played
    const no = `Hand ${many(r.n + 1)} of ${many(S.rows.length)}, in the order ${h.typed ? 'you typed them in' : 'of your file'}.${h.id && !h.typed ? ` The site’s number for it is ${h.id}.` : ''}`;
    const day = dayText(h.date);
    return `<tr class="mh-row${S.open === h.id ? ' sel' : ''}${r.any ? '' : ' off'}" data-id="${esc(h.id)}" tabindex="0">` +
      `<td class="no" data-tip="${esc(no)}">${many(r.n + 1)}</td>` +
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
    return `<table class="mh-list"><thead><tr>${th('n', '#', 'r')}${th('date', 'DATE')}<th>HAND</th>${th('seat', 'SEAT')}<th>THE SPOT</th>${th('net', 'RESULT, BB', 'r net', NET_TIP)}${th('street', 'WORST DECISION')}<th>YOU</th>` +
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

  const CHART_COLOR = { raise: '#c24345', call: '#5ca75f', check: '#5ca75f', fold: '#4a78c8' };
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

  // A leak or a stat was clicked: the list, with only the hands of its mistakes.
  function openLeak(i) {
    const l = S.leaks?.[i];
    if (!l) return;
    S.leak = { label: l.label, text: l.text, ids: new Set(l.ids), at: l.at };
    S.view = 'hands'; S.open = null; S.step = null; S.all = false; S.sort = { key: 'lost', dir: -1 };
    renderViews(); renderList(); renderFilters();
    els.main.querySelector('#mh-views')?.scrollIntoView({ block: 'nearest' });
  }
  const viewsHtml = () => `<div class="seg">${[['hands', 'HANDS'], ['leaks', 'LEAKS'], ['stats', 'YOU VS THE SOLVE'], ['chart', 'PREFLOP CHART'], ['time', 'OVER TIME']].map(([k, label]) =>
    `<button type="button" class="${S.view === k ? 'active' : ''}" data-act="view" data-v="${k}">${label}</button>`).join('')}</div>`;
  function renderViews() {
    const box = els.main.querySelector('#mh-views');
    if (box) box.innerHTML = viewsHtml();
  }

  function renderList() {
    if (room.px && room.id !== S.open) setRoom(0);
    const box = els.main.querySelector('#mh-listbox');
    if (box) box.innerHTML = S.view === 'leaks' ? leaksHtml() : S.view === 'stats' ? statsHtml() : S.view === 'chart' ? chartHtml() : S.view === 'time' ? timeHtml() : listHtml();
    const sum = els.main.querySelector('#mh-fsum');
    if (sum) sum.innerHTML = keptHtml();
  }

  // ----------------------------------------------------------- filters --

  // One line of buttons over the list; each opens a small box of picks.
  const FILTER_NAME = { date: 'Date', spot: 'Spot', seats: 'Seat', streets: 'Worst street', cards: 'Hole cards', lost: 'Lost' };
  const dayWords = (a, b) => (a && b ? daysText([a, b]) : dayText(a || b));
  const keptHtml = () => (S.kept
    ? `<span><b>${many(S.kept.n)}</b> of ${many(S.rows.length)} hands${S.doc?.pre ? ` · ${bbText(S.kept.lost)} bb lost` : ''}</span>` +
      `<button type="button" class="mh-fx" data-act="fclear" data-tip="Takes every filter off.">CLEAR</button>`
    : '');
  // the leak whose hands the list shows, as one more button of the line
  const leakChip = () => (S.leak && S.view === 'hands'
    ? `<button type="button" class="mh-fb on mh-leakchip" data-act="lclear" data-tip="The list shows only these hands, and each opens at that decision. Click to show every hand again.">${esc(S.leak.label)}: <b>${esc(S.leak.text)}</b><em>✕</em></button>`
    : '');
  // are the two days of the filter the session's last `n` days?
  const lastDays = n => { const last = daysOf(S.rows).last; return !!last && S.filter.to === last && S.filter.from === dayBefore(last, n - 1); };
  function popHtml(kind) {
    const f = S.filter;
    const n = S.counts || (S.counts = pickCounts(S.rows));
    const chip = (set, key, label, count) => `<button type="button" class="mh-pick${f[set].has(key) ? ' on' : ''}${count ? '' : ' zero'}" data-act="fpick" data-set="${set}" data-v="${esc(key)}" aria-pressed="${f[set].has(key)}">${esc(label)}<i>${many(count || 0)}</i></button>`;
    const chips = (set, pairs) => `<div class="picks">${pairs.map(([k, label]) => chip(set, String(k), label, n[set][k])).join('')}</div>`;
    const off = isOn(f, kind) ? `<button type="button" class="mh-fx" data-act="fkind" data-k="${kind}">CLEAR</button>` : '';
    const head = text => `<div class="hd"><span>${text}</span>${off}</div>`;
    let body = '';
    if (kind === 'date') {
      const d = daysOf(S.rows);
      const lim = `min="${d.first}" max="${d.last}"`;
      body = head(d.first ? `Played ${esc(dayWords(d.first, d.last === d.first ? '' : d.last))}` : 'These hands have no dates') +
        `<div class="days"><label>From <input type="date" data-f="from" value="${esc(f.from)}" ${lim}></label><label>To <input type="date" data-f="to" value="${esc(f.to)}" ${lim}></label></div>` +
        `<div class="picks">${[[1, 'Last day played'], [7, 'Last 7 days'], [30, 'Last 30 days']].map(([v, label]) =>
          `<button type="button" class="mh-pick${lastDays(v) ? ' on' : ''}" data-act="fday" data-v="${v}" data-tip="Counted back from the last day of this session, ${esc(dayText(d.last))}.">${label}</button>`).join('')}</div>`;
    } else if (kind === 'spot') {
      body = head('The pot before the flop') + chips('pots', POTS) +
        `<div class="hd"><span>Your part in it</span></div>` + chips('parts', PARTS) +
        `<div class="hd"><span>Players on the flop</span></div>` + chips('flops', FLOPS);
    } else if (kind === 'seats') {
      body = head('The seat you played from') + chips('seats', seatsOf(S.rows).map(p => [p, p]));
    } else if (kind === 'streets') {
      body = head('The street of your costliest decision') + chips('streets', STREETS);
    } else if (kind === 'lost') {
      body = head('What the hand lost against the solve') +
        `<div class="picks">${LOSSES.map(([v, label]) => `<button type="button" class="mh-pick${f.lost === v ? ' on' : ''}" data-act="flost" data-v="${v}">${label}</button>`).join('')}</div>` +
        `<div class="days"><label>At least <input type="number" min="0" step="0.5" data-f="lost" value="${f.lost >= 0.5 ? f.lost : ''}"> bb</label></div>`;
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
    return `<span class="k">FILTERS</span>${KINDS.map(btn).join('')}${leakChip()}<span class="mh-fsum" id="mh-fsum">${keptHtml()}</span>${S.pop ? popHtml(S.pop) : ''}`;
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
      const last = daysOf(S.rows).last;
      if (lastDays(+v)) { f.from = ''; f.to = ''; } else if (last) { f.from = dayBefore(last, +v - 1); f.to = last; }
    } else return !!t.closest('#mh-pop');
    filtered();
    return true;
  }

  // How fast the flops go: over about the last minute once the page has
  // watched that long, the average of the check until then. The tooltip says
  // which, and gives the other.
  function paceHtml(run) {
    if (!(run.done > 0)) return `running ${esc(ranText((Date.now() - run.since) / 1000))}`;
    const all = run.seconds / run.done, now = recentPace(run.marks);
    if (now == null) return `<span data-tip="The average over the ${many(run.done)} flops solved in this check so far.">${esc(paceText(all))} so far</span>`;
    return `<span data-tip="How fast the flops went over about the last minute of solving. The average over the whole check so far is ${esc(paceText(all))}.">${esc(paceText(now))} now</span>`;
  }

  // The CHECK button, the progress beside it and the game it runs against.
  function runHtml() {
    const doc = S.doc;
    if (!doc) return '';
    const run = runningHere() ? S.run : null;
    const other = S.run && !run;
    const waiting = S.rows.filter(r => r.job && !r.flop).length;
    let left = '';
    if (run) {
      let what;
      if (run.phase === 'pre') what = `<b>Checking before the flop:</b> hand ${many(Math.min(run.done + 1, run.total))} of ${many(run.total)}`;
      else if (run.sizing) what = `<b>Sizing up the flops:</b> ${many(run.done)} of ${many(run.total)} · the quickest are solved first`;
      else {
        // the hand whose flop is on the solver now, then the pace and what is left
        const now = run.hand ? doc.hands.find(h => h.id === run.hand) : null;
        // quickest first: the flops to come are bigger than the ones done
        const bySize = run.work > 0 && run.done > 0;
        const bits = [
          `<b>Solving flop ${many(Math.min(run.done + 1, run.total))} of ${many(run.total)}</b>`,
          now && now.board.length >= 3 ? `<span class="nw">${cards(now.cards)} on ${cards(now.board.slice(0, 3))}</span>` : '',
          // the server's clock moves when a flop ends: until the first one has, the page counts
          paceHtml(run),
          bySize && timeLeft(secondsLeft(run))
            ? `<span data-tip="The quickest flops are solved first, so the ones still to come take longer each. The time left goes by their size, not their number.">${esc(timeLeft(secondsLeft(run)))}</span>`
            : esc(timeLeft(secondsLeft(run))),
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
        const big = S.rows.filter(r => r.job && !r.flop && r.tag === TOO_BIG).length;
        const hands = n => `${many(n)} hand${n === 1 ? '' : 's'}`;
        const restTip = `Solves the flop${waiting === 1 ? '' : 's'} of the ${hands(waiting)} whose flop is not solved yet. Everything checked so far is kept.`;
        const bigTip = `The flop${big === 1 ? '' : 's'} of ${big === waiting ? (big === 1 ? 'this hand' : 'these hands') : `${many(big)} of these hands`} did not fit the graphics card last time. ` +
          (S.opts.gpuOnly ? 'With GPU only ticked they are tried again, and left out again unless the card has more room now. Untick GPU only to solve them on the processor, which is slow.' : 'GPU only is not ticked, so this time they are solved on the processor, which is slow.');
        const fresh = doc.hands.filter(h => !doc.pre[h.id]).length;
        const newBtn = !fresh ? '' : `<span ${can ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn primary sm" data-act="new" ${off} data-tip="Checks the hands typed in since the last check. The others keep theirs, unless another game is open in the Preflop Lab now: then every hand is checked against that one.">CHECK THE ${fresh === 1 ? 'NEW HAND' : `${fresh} NEW HANDS`}</button></span>`;
        left = newBtn + (waiting ? `<span ${can || !other ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn primary sm" data-act="rest" ${other ? 'disabled' : ''} data-tip="${esc(restTip)}">CHECK THE REST · ${hands(waiting).toUpperCase()}</button></span>` +
          (big ? `<span class="mh-big" data-tip="${esc(bigTip)}">${many(big)} too big for the GPU</span>` : '') : '') +
          `<span ${can ? '' : `data-tip="${esc(why)}"`}><button type="button" class="btn sm" data-act="check" ${off} data-tip="Checks every hand again, against the game that is open in the Preflop Lab now.">CHECK AGAIN</button></span>`;
      }
    }
    // how the flops are solved: shown where a check can be started
    if (!run && canChoose() && (!doc.pre || waiting || S.game)) {
      const seg = (v, label, tip) => `<button type="button" data-act="order" data-v="${v}" class="${S.opts.order === v ? 'active' : ''}" aria-pressed="${S.opts.order === v}" data-tip="${esc(tip)}">${label}</button>`;
      left += `<span class="mh-opts"><span class="seg" role="group" aria-label="The order the flops are solved in">` +
        seg('quickest', 'QUICKEST FIRST', 'Solves the small flops first, so most hands are checked early and the long solves come last.') +
        seg('file', 'FILE ORDER', 'Solves the flops in the order of the hands in your file.') + `</span>` +
        `<label class="chk" data-tip="Never solves a flop on the processor. A flop too big for the graphics card is left out and marked, and the check stops with a note if the card cannot be used. Without the tick such a flop is solved on the processor, which can take many minutes."><input type="checkbox" data-act="gpuonly" ${S.opts.gpuOnly ? 'checked' : ''}> GPU only</label></span>`;
    }
    const g = run || !doc.pre ? S.game : doc.game;
    const how = 'Before the flop every hand is walked down the game open in the Preflop Lab; a hand with fewer players is played from the later seats. A hand that two players take to the flop then gets its own flop solve, with the two ranges that reach it and the bet sizes really used. What a decision lost is what the best solved action is worth with your cards, less what yours is worth.';
    const gameLine = g
      ? `${doc.pre && !run ? 'Checked against' : 'Checks against'} the Preflop Lab game: <b>${esc(g.text)}</b>${g.models ? ' <span class="mh-tag" data-tip="A seat of this game plays a player model, so the check is against that table, not against GTO.">player model</span>' : ''}`
      : S.game === undefined ? 'Looking at the game in the Preflop Lab…' : `<span class="warn">${esc(S.gameWhy || '')}</span>`;
    // another session's check is running: say so here too, with the way to it
    const elsewhere = other
      ? `<span class="mh-prog" role="status"><span class="mh-live"></span><span>“${esc(titleOf(S.run.name))}” is being checked: ${esc(busyText(S.run).replace('checking hands · ', ''))}</span>` +
        `<button type="button" class="btn sm" data-act="goto" data-tip="Opens the session that is being checked, where STOP is.">SHOW IT</button></span>`
      : '';
    return `${left}${elsewhere}<span class="mh-game">${gameLine} <button type="button" class="info-dot" aria-label="How the check works" data-tip="${esc(how)}">?</button></span>` +
      (S.note ? `<span class="mh-note" role="alert">${esc(S.note)}</span>` : '');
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
    if (!doc) {
      els.main.innerHTML = `<div class="mh-empty"><h1>My Hands</h1><p>${S.name ? esc(S.note || 'Loading…')
        : 'Drop a hand history file on the left. Each hand is checked against the solve, and the list shows where your play cost the most, worst first.'}</p></div>`;
      return;
    }
    const scored = S.rows.filter(r => r.score);
    const sum = doc.pre ? sessionSummary(scored.map(r => r.score)) : null;
    const waiting = S.rows.filter(r => r.job && !r.flop).length;
    const meta = [`${doc.hands.length} ${doc.hands.length === 1 ? 'hand' : 'hands'}`];
    if (sum) {
      // a hand whose flop is still to be solved is checked in part until it is
      const soon = S.rows.filter(r => r.job && !r.flop && r.score && !r.score.tag).length;
      sum.checked -= soon;
      sum.partly += soon;
      meta.push(`${sum.checked} checked in full`);
      if (sum.partly) meta.push(`<span data-tip="A hand is checked in part when the play leaves what the solve covers: three or more players on the flop, or a play the solve never makes. The grey tag in its row says which.">${sum.partly} in part</span>`);
      const fresh = doc.hands.filter(h => !doc.pre[h.id]).length;
      if (fresh) meta.push(`${fresh} not checked yet`);
      if (sum.unchecked) meta.push(`<span data-tip="Hands that do not fit the game: more players than it has seats, a straddle, a tournament hand. The grey tag in the row says which.">${sum.unchecked} not checked</span>`);
    }
    const tiles = sum ? `<div class="mh-tiles">` + [['pre', 'Lost before the flop'], [0, 'Lost on the flop'], [1, 'Lost on the turn'], [2, 'Lost on the river']]
      .map(([k, label]) => `<div><small>${label}</small><b>${bbText(sum.streets[k])}<em>bb</em></b></div>`).join('') + `</div>` : '';
    els.main.innerHTML =
      `<h1>${esc(doc.title || doc.name)}</h1>` +
      `<div class="mh-meta">${meta.join(' · ')}</div>` +
      `<div class="mh-run" id="mh-run">${runHtml()}</div>` +
      (sum ? `<div class="mh-short"><div class="k">IN SHORT</div>${shortHtml(sum, waiting)}</div>${tiles}` : '') +
      (sum ? `<div class="mh-views" id="mh-views">${viewsHtml()}</div>` : '') +
      `<div id="mh-listbox"></div>`;
    // the leaks need a check; a session that lost its own goes back to the list
    if (!sum) S.view = 'hands';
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
    const [a, b] = r.hand.cards.map(c => [RANKS.indexOf(c[0]), c[1]]);
    const hi = 12 - Math.max(a[0], b[0]), lo = 12 - Math.min(a[0], b[0]);
    // Browse's grid: pairs on the diagonal, suited above it, offsuit below
    const cell = hi === lo ? [hi, hi] : a[1] === b[1] ? [hi, lo] : [lo, hi];
    // Bet sizing gets the hand's real sizes with common ones beside them, as
    // wide as the machine has room for; the tree is then another one than the
    // check's, so the decision is found again by the hand's own steps
    openHand({
      spot: job.spot, board: job.spot.board, menus: browseMenus(r.hand),
      steps: job.steps.slice(0, (at.d.path || []).length), player: job.hero, cell,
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
      S.view = v; S.open = null; S.step = null; S.lall = false;
      if (v !== 'hands') S.leak = null;
      renderViews(); renderList(); renderFilters();
      return;
    }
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
    if (act === 'why') return void whyOne(t.closest('[data-act]').dataset.id);
    if (act === 'goto') return void (S.run && select(S.run.name));
    if (act === 'order') { S.opts.order = t.closest('[data-act]').dataset.v === 'file' ? 'file' : 'quickest'; keepOpts(); renderRun(); return; }
    if (act === 'gpuonly') { S.opts.gpuOnly = !!t.closest('[data-act]').checked; keepOpts(); renderRun(); return; }
    if (act === 'step') return void stepTo(+t.closest('[data-act]').dataset.to);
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

  watch(true);
  return {
    show,
    /** A running check in a few words for the top bar ('' when none runs). */
    busy: () => busyText(S.run),
  };
}
