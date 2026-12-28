// REPORTS "as CSV": the point of the hand on the screen as a table for a
// spreadsheet, a line per flop or a line per kind of hand on each flop (the
// Hand classes view). No DOM here; tools/test_report_csv.mjs.
//
// Nothing is worked out here. The first line, all flops together, is the page's
// own average, so the file cannot say something else than the page does.
//
// Percentages are numbers from 0 to 100, an EV is in the units of the pot or
// in those its heading names. A number the report does not have is an empty
// field, not a 0.

import { MADE_LABELS, DRAW_LABELS, EQA_LABELS } from './classify.js';

const GROUPINGS = [['made', 'Made hands', MADE_LABELS], ['draw', 'Draws', DRAW_LABELS], ['eqa', 'Equity', EQA_LABELS]];

/** A field. A spreadsheet runs text that begins like a formula (some also in
 *  wide letters), and people type names: it gets an apostrophe in front. */
function field(x) {
  if (typeof x === 'number') return String(x);
  const text = String(x ?? '').replace(/^\s*[=+\-@\uff1d\uff0b\uff0d\uff20]/, "'$&");
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

/** Excel takes a file for the computer's old alphabet unless a mark in front
 *  says it is not. Plain English letters need none. */
function csv(lines) {
  const text = lines.map(line => line.map(field).join(',') + '\r\n').join('');
  return /[^ -~\r\n]/.test(text) ? `\ufeff${text}` : text;
}

const num = (x, digits, times = 1) => (Number.isFinite(x) ? +(x * times).toFixed(digits) : null);
const pct = x => num(x, 2, 100);
/** "Ks8h4d" as "Ks 8h 4d". */
const flop = r => r.label ?? r.board.replace(/..(?=.)/g, '$& ');

/** Every action on these flops, the largest bet first as on the page. */
function actionsOf(rows) {
  return [...new Set(rows.flatMap(r => r.strat?.actions || []))].reverse();
}
/** How often each of `actions` is taken; nothing where the hand never gets to this point. */
function shares(actions, strat, freqs = strat?.freqs) {
  const played = freqs?.some(f => f > 0);
  return actions.map(a => (played ? pct(freqs[strat.actions.indexOf(a)]) : null));
}

/**
 * A line per flop. `rows`: all flops together (`label`), then each flop
 * (`board`), as `{ share, pot, exploit_pct, strat: { actor, actions, freqs } | null,
 * players: [{ ev, eq, eqr, w, hasEq, cats }, ...] }`. `names`: the players,
 * first to act first. `ev`: the name of the EV. `eqr`: false where there is
 * none. `when`: said after a player's numbers if they are of another point than
 * the actions. `about`: [heading, text] for what is the same on every line.
 */
export function flopsCsv(rows, { names, ev, eqr, when = '', about }) {
  const actions = actionsOf(rows), who = names[rows.find(r => r.strat)?.strat.actor];
  const head = ['Flop', 'Weight %', 'Pot',
    ...names.flatMap(n => [`${n} equity %`, `${n} ${ev}`, ...(eqr ? [`${n} EQR %`] : [])].map(h => h + when)),
    ...actions.map(a => `${who} ${a} freq %`), 'Solved to % of pot', ...about.map(([h]) => h)];
  const player = p => {
    const never = p.w === 0 && p.ev === 0, hasEq = !never && p.hasEq !== false;
    return [hasEq ? pct(p.eq) : null, never ? null : num(p.ev, 4), ...(eqr ? [hasEq ? pct(p.eqr) : null] : [])];
  };
  return csv([head, ...rows.map(r => [flop(r), num(r.share, 4, 100), num(r.pot, 4), ...r.players.flatMap(player),
    ...shares(actions, r.strat), num(r.exploit_pct, 3), ...about.map(([, text]) => text)])]);
}

/** A line per flop, player and kind of hand. A hand is in one line of each
 *  `Grouping`. `rows` and the rest as in flopsCsv. */
export function classesCsv(rows, { names, ev, about }) {
  const actions = actionsOf(rows);
  const head = ['Flop', 'Weight %', 'Pot', 'Player', 'Grouping', 'Hand class', 'Share of range %', ev, 'Equity %',
    ...actions.map(a => `${a} freq %`), ...about.map(([h]) => h)];
  const lines = [head];
  for (const r of rows) r.players.forEach((p, i) => {
    for (const [key, title, labels] of GROUPINGS) {
      const list = p.cats?.[key] || [], total = list.reduce((sum, c) => sum + c.w, 0);
      Object.values(labels).forEach((label, k) => {
        const c = list[k];
        if (!(c?.w > 0)) return;
        lines.push([flop(r), num(r.share, 4, 100), num(r.pot, 4), names[i], title, label, pct(c.w / total), num(c.ev, 4), pct(c.eq),
          ...shares(actions, r.strat, r.strat?.actor === i ? c.freqs : null), ...about.map(([, text]) => text)]);
      });
    }
  });
  return csv(lines);
}

/** "BTN vs BB SRP - BB Check, BTN Bet 3.3 (33%) - flops.csv". Of a long line
 *  the end is kept: that is what tells two files of a report apart. */
export function csvName(title, line, what) {
  const clean = s => [...String(s ?? '').replace(/[\\/:*?"<>|\x00-\x1f]+/g, ' ').replace(/\s+/g, ' ').trim()];
  const name = clean(title).slice(0, 80).join('').trim() || 'report', at = clean(line);
  return `${[name, at.length > 80 ? `..${at.slice(-78).join('')}` : at.join(''), what].filter(Boolean).join(' - ')}.csv`;
}
