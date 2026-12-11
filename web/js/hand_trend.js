// My Hands over time: what the mistakes cost per 100 hands sitting by
// sitting, week by week or month by month, and each of the biggest leaks
// then and now.
//
// Pure, no page (`node tools/test_hand_trend.mjs`). The rows are the list's
// own (`rowsOf` in my_hands.js); a hand's date is 'YYYY-MM-DD HH:MM:SS' as
// the file has it, and a hand without one is left out and counted.

import { factsOf, leaksOf, leakKey } from './hand_leaks.js';

/** The spans the hands can be cut into, with the button's words. */
export const SPANS = [['sitting', 'SITTING'], ['week', 'WEEK'], ['month', 'MONTH']];
/** A break of more than this many minutes starts a new sitting. */
export const SITTING_GAP = 60;
/** Then and now are compared from this many checked hands with a date. */
export const TREND_HANDS = 300;
/** A leak with fewer mistakes than this, then and now together, is too thin to call. */
export const TREND_MISTAKES = 8;

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const parts = date => (date || '').match(/^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2}))?/);
// minutes on the file's own clock, no time zone
const stamp = date => { const m = parts(date); return m ? Date.UTC(+m[1], +m[2] - 1, +m[3], +(m[4] || 0), +(m[5] || 0)) / 60000 : NaN; };
const iso = t => new Date(t).toISOString().slice(0, 10);
/** The Monday of a day's week ('YYYY-MM-DD'). */
export function weekStart(day) {
  const m = parts(day);
  const t = Date.UTC(+m[1], +m[2] - 1, +m[3]);
  return iso(t - ((new Date(t).getUTCDay() + 6) % 7) * 86400000);
}
/** "3 Mar", with the year when `year` is set. */
export function shortDay(date, year = false) {
  const m = parts(date);
  return m ? `${+m[3]} ${MONTHS[+m[2] - 1]}${year ? ` ${m[1]}` : ''}` : '';
}

/** The checked hands that have a date, oldest first, and how many have none. */
export function dated(rows) {
  const list = [];
  let undated = 0;
  for (const row of rows) {
    if (!row.any) continue;
    if (parts(row.hand.date)) list.push(row); else undated++;
  }
  list.sort((a, b) => (a.hand.date < b.hand.date ? -1 : a.hand.date > b.hand.date ? 1 : (a.n || 0) - (b.n || 0)));
  return { list, undated };
}

/**
 * The hands cut into sittings, weeks or months, oldest first:
 * `{ periods, hands, undated }`, a period being
 * `{ key, label, sub, title, from, to, hands, lost, per100, ids, open }`.
 * `label` is short (under a bar), `title` says it in full; `open` marks the
 * last week or month when its days are not over at the last hand ("so far").
 */
export function periodsOf(rows, by = 'month') {
  const { list, undated } = dated(rows);
  const periods = [];
  let cur = null, last = NaN, sitting = 0;
  for (const row of list) {
    const date = row.hand.date, day = date.slice(0, 10), t = stamp(date);
    if (by === 'sitting' && !(t - last <= SITTING_GAP)) sitting++;
    last = t;
    const key = by === 'month' ? day.slice(0, 7) : by === 'week' ? weekStart(day) : `s${sitting}`;
    if (!cur || cur.key !== key) periods.push(cur = { key, from: date, to: date, hands: 0, lost: 0, ids: [] });
    cur.to = date;
    cur.hands++;
    cur.lost += row.lost || 0;
    cur.ids.push(row.hand.id);
  }
  const years = new Set(periods.map(p => p.from.slice(0, 4))).size > 1;
  const clock = date => (parts(date)?.[4] ? date.slice(11, 16) : '');
  periods.forEach((p, i) => {
    p.per100 = p.hands ? p.lost / p.hands * 100 : 0;
    const m = parts(p.from);
    if (by === 'month') {
      p.label = `${MONTHS[+m[2] - 1]}${years ? ` ${m[1].slice(2)}` : ''}`;
      p.title = `${MONTHS[+m[2] - 1]} ${m[1]}`;
      // the month is over when its last day has been played, or a later one
      const end = iso(Date.UTC(+m[1], +m[2], 0));
      p.open = i === periods.length - 1 && p.to.slice(0, 10) < end;
    } else if (by === 'week') {
      p.label = shortDay(p.key, years);
      p.title = `Week of ${shortDay(p.key, true)}`;
      p.open = i === periods.length - 1 && p.to.slice(0, 10) < iso(stamp(p.key) * 60000 + 6 * 86400000);
    } else {
      p.label = shortDay(p.from, years);
      p.sub = clock(p.from);
      const same = p.from.slice(0, 10) === p.to.slice(0, 10);
      const till = same && clock(p.to) === clock(p.from) ? '' : ` to ${same ? '' : `${shortDay(p.to)} `}${clock(p.to)}`;
      p.title = `${shortDay(p.from, true)}${clock(p.from) ? `, ${clock(p.from)}${till}` : ''}`;
      p.open = false;
    }
  });
  return { periods, hands: list.length, undated };
}

/**
 * The costliest leaks (`leaksOf` by `by`) in the first third of the hands
 * and in the last third: `{ then, now, leaks }`, or null with fewer than
 * `TREND_HANDS` hands. `then` / `now` are `{ from, to, hands }`; a leak
 * keeps `{ key, where, what, ids, at, lost, mistakes }` and gets `then` and
 * `now` (bb per 100 hands), `points` (bb per 100 hands in up to `chunks`
 * equal runs of hands, for a small line) and `verdict`: 'fixed' or 'worse'
 * when the number of mistakes moved more than chance does (two standard
 * errors of a count) and the cost moved the same way, 'early' with fewer
 * than `TREND_MISTAKES` mistakes to go by, else 'same'.
 */
export function trendsOf(rows, { top = 6, by = 'spot', chunks = 8 } = {}) {
  const { list } = dated(rows);
  const n = list.length;
  if (n < TREND_HANDS) return null;
  const third = Math.floor(n / 3);
  const runs = Math.min(chunks, Math.floor(n / 150));
  const picked = new Map(leaksOf(list, by).leaks.slice(0, top).map(l => [l.key, {
    key: l.key, where: l.where, what: l.what, ids: l.ids, at: l.at, lost: l.lost, mistakes: l.mistakes,
    a: 0, b: 0, lostThen: 0, lostNow: 0, sums: Array(runs).fill(0),
  }]));
  const sizes = Array(runs).fill(0);
  list.forEach((row, i) => {
    const run = Math.min(runs - 1, Math.floor(i * runs / n));
    sizes[run]++;
    for (const f of factsOf(row)) {
      if (!(f.loss > 0)) continue;
      const l = picked.get(leakKey(f, by));
      if (!l) continue;
      l.sums[run] += f.loss;
      if (i < third) { l.a++; l.lostThen += f.loss; } else if (i >= n - third) { l.b++; l.lostNow += f.loss; }
    }
  });
  const span = part => ({ from: part[0].hand.date, to: part[part.length - 1].hand.date, hands: part.length });
  return {
    then: span(list.slice(0, third)), now: span(list.slice(n - third)),
    leaks: [...picked.values()].map(({ a, b, lostThen, lostNow, sums, ...l }) => {
      const then = lostThen / third * 100, now = lostNow / third * 100;
      const z = a + b ? (a - b) / Math.sqrt(a + b) : 0;
      const verdict = a + b < TREND_MISTAKES ? 'early' : z >= 2 && now < then ? 'fixed' : z <= -2 && now > then ? 'worse' : 'same';
      return { ...l, then, now, verdict, points: runs >= 3 ? sums.map((x, k) => x / sizes[k] * 100) : [] };
    }),
  };
}

/** A round number at or above `x` for the top of a scale: 1, 2 or 5 times a power of ten. */
export function niceTop(x) {
  if (!(x > 0)) return 1;
  const p = 10 ** Math.floor(Math.log10(x));
  for (const m of [1, 2, 5, 10]) if (m * p >= x - 1e-9) return m * p;
  return 10 * p;
}
