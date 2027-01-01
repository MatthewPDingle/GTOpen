// REPORTS "as CSV": the point of the hand on the screen as a table for a
// spreadsheet. The ordinary flop and hand class files start with the page's
// own average. The aggregation table ends with it. Exact hands are read only on a click.
// No DOM here; tools/test_report_csv.mjs.
//
// Percentages are numbers from 0 to 100, an EV is in the units of the pot or
// in those its heading names. A number the report does not have is an empty
// field, not a 0.

import { MADE_LABELS, DRAW_LABELS, EQA_LABELS } from './classify.js';
import { comboName } from './cards.js';

const GROUPINGS = [['made', 'Made hands', MADE_LABELS], ['draw', 'Draws', DRAW_LABELS], ['eqa', 'Equity', EQA_LABELS]];

/** A field. A spreadsheet runs text that begins like a formula (some also in
 *  wide letters), and people type names: it gets an apostrophe in front. */
function field(x) {
  if (typeof x === 'number') return String(x);
  const text = String(x ?? '').replace(/^\s*[=+\-@\uff1d\uff0b\uff0d\uff20]/, "'$&");
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

const record = line => line.map(field).join(',') + '\r\n';

/** Excel takes a file for the computer's old alphabet unless a mark in front
 *  says it is not. Plain English letters need none. */
function csv(lines) {
  const text = lines.map(record).join('');
  return /[^ -~\r\n]/.test(text) ? `\ufeff${text}` : text;
}

const num = (x, digits, times = 1) => (Number.isFinite(x) ? +(x * times).toFixed(digits) : null);
const pct = x => num(x, 2, 100);
/** "Ks8h4d" as "Ks 8h 4d". */
const flop = r => r.label ?? r.board.replace(/[\s,]/g, '').replace(/..(?=.)/g, '$& ');

/** Two sizes less than a hundredth apart read the same. The larger gets a
 *  number, so that each keeps its own column: "Bet 3.33 (33%) #2". */
function apart(actions) {
  return actions.map((a, i) => {
    const before = actions.slice(0, i).filter(b => b === a).length;
    return before ? `${a} #${before + 1}` : a;
  });
}
/** Every action on these flops, the largest bet first as on the page. */
function actionsOf(rows) {
  return [...new Set(rows.flatMap(r => apart(r.strat?.actions || [])))].reverse();
}
/** How often each of `actions` is taken; nothing where the hand never gets to this point. */
function shares(actions, strat, freqs = strat?.freqs) {
  const played = freqs?.some(f => f > 0), own = apart(strat?.actions || []);
  return actions.map(a => (played ? pct(freqs[own.indexOf(a)]) : null));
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

/** Read the small, fixed-width records from report_combos.rs. Each board has
 *  a ten-byte header, then both ranges in solver order. Only the actor has
 *  action columns. Count a hand by its reach times the hands it can meet. */
function comboLines(buffer, rows, actions, { names, about }) {
  const data = new DataView(buffer), lines = [];
  const check = ok => { if (!ok) throw new Error('The saved combos do not match this report. Reopen it or run it again.'); };
  const short = i => data.getUint16(i, true), float = i => data.getFloat32(i, true);
  const percent = i => short(i) === 65535 ? null : short(i) / 100;
  const info = about.map(([, text]) => text);
  let at = 0;
  for (const r of rows) {
    check(at + 10 <= data.byteLength && data.getUint32(at) === 0x47544331); // GTC1
    const actor = data.getUint8(at + 4), n = data.getUint8(at + 5);
    check(actor === r.strat.actor && n === r.strat.actions.length);
    const counts = [short(at + 6), short(at + 8)];
    at += 10;
    const own = apart(r.strat.actions), indices = actions.map(a => own.indexOf(a));
    const board = [flop(r), num(r.share, 4, 100), num(r.pot, 4)];
    for (const [p, count] of counts.entries()) {
      const width = 16 + (p === actor ? 6 * n : 0), end = at + count * width;
      check(end <= data.byteLength);
      let mass = 0;
      for (let i = at; i < end; i += width) mass += float(i + 2) * float(i + 6);
      for (; at < end; at += width) {
        const a = data.getUint8(at), b = data.getUint8(at + 1), reach = float(at + 2), valid = float(at + 6);
        check(a < 52 && b < 52 && a !== b && reach > 0 && valid > 0 && Number.isFinite(mass));
        const perAction = read => indices.map(i => p === actor && i >= 0 ? read(at + 16 + 6 * i) : null);
        lines.push(record([...board, names[p], comboName(a, b), num(reach, 6, 100), num(valid, 6),
          num(reach * valid / mass, 6, 100), num(float(at + 10), 4), percent(at + 14),
          ...perAction(percent), ...perAction(i => num(float(i + 2), 4)), ...info]));
      }
    }
  }
  check(at === data.byteLength);
  return lines.join('');
}

/** Exact hands belong to a particular board. No synthetic average combo.
 *  Encode each batch to a Blob before reading the next, so neither the raw
 *  hands nor a CSV-sized string for the whole report need to stay in memory. */
export async function combosCsv(rows, what, read) {
  const actions = actionsOf(rows);
  const head = ['Flop', 'Weight %', 'Pot', 'Player', 'Combo', 'Reach %', 'Opponent combos', 'Share of range %',
    what.ev, 'Equity %', ...actions.map(a => `${a} freq %`), ...actions.map(a => `${a} ${what.ev}`), ...what.about.map(([h]) => h)];
  const parts = [record(head)];
  let wide = /[^ -~\r\n]/.test(parts[0]);
  for (let i = 0; i < rows.length; i += 8) {
    const batch = rows.slice(i, i + 8);
    const data = await read(batch.map(r => r.combos));
    const text = comboLines(data, batch, actions, what);
    if (text) parts.push(new Blob([text]));
    wide ||= /[^ -~\r\n]/.test(text);
  }
  if (parts.length === 1) throw new Error('No combos reach this decision on the selected flops.');
  if (wide) parts.unshift('\ufeff');
  return new Blob(parts, { type: 'text/csv;charset=utf-8' });
}

/** The aggregation table has the action in chips, including the amount of a shove.
 *  Its kind tells a bet from a raise even when both are called "All-in". */
function chipAction(node, i) {
  const kind = node.kinds[i].toUpperCase();
  const amount = node.actions[i].match(/[\d.]+/);
  return amount && (kind === 'BET' || kind === 'RAISE') ? kind + ' ' + +amount[0] : kind;
}

/** An aggregation table, as other solvers write one over many flops. Readers skip exactly three physical
 *  lines and drop the last row. Global % is the chance of reaching this line
 *  on THIS board, not the board's share of the filtered report. */
export function aggregateCsv(rows, { name, history, line }) {
  const [all, ...flops] = rows;
  // This table uses the matched pot for the player facing a bet.
  // A raise first pays the previous call. Use the pots, not rounded labels.
  let call = 0;
  const path = line ? line.split(',').map((step, d) => {
    call = history[d + 1].pot - history[d].pot - call;
    return chipAction(history[d], +step.slice(1));
  }) : [];
  const menu = all.strat;
  const actions = actionsOf([all]);
  const head = ['Flop', 'Global %', 'OOP Equity', 'OOP EV', 'OOP EQR', 'IP Equity', 'IP EV', 'IP EQR',
    ...apart(menu.actions.map((_, i) => chipAction(menu, i))).reverse().map(a => a + ' freq')];
  const root = flops.reduce((sum, r) => sum + r.rootW * (r.weight || 1), 0);
  const row = r => {
    const first = r === all ? root : r.rootW;
    const global = first > 0 ? num(r.players[0].w / first, 4, 100) : null;
    const player = (p, i) => {
      if (p.w === 0 && p.ev === 0) return [null, null, null];
      const eq = p.hasEq === false ? null : p.eq;
      // It pools the EV and equity before dividing, not the individual ratios.
      const pot = i === menu.actor ? r.pot - call : r.pot;
      let eqr = null;
      if (eq > 0.02 && pot > 0) {
        if (r === all) eqr = p.ev / (pot * eq);
        else if (p.hasEqr !== false && p.eqr != null) eqr = p.eqr * r.pot / pot;
      }
      return [pct(eq), num(p.ev, 4), pct(eqr)];
    };
    return [r === all ? '  ' : flop(r), global, ...r.players.flatMap(player), ...shares(actions, r.strat)];
  };
  return csv([['Aggregation analysis', 'GTOpen', ' EV in chips'], ['File', name.replace(/[\r\n]+/g, ' ')],
    ['Action Line', ['Root', ...path].join(' ')], head, ...flops.map(row), row(all)]);
}

/** "BTN vs BB SRP - BB Check, BTN Bet 3.3 (33%) - flops.csv". Of a long line
 *  the end is kept: that is what tells two files of a report apart. */
export function csvName(title, line, what) {
  const clean = s => [...String(s ?? '').replace(/[\\/:*?"<>|\x00-\x1f]+/g, ' ').replace(/\s+/g, ' ').trim()];
  const name = clean(title).slice(0, 80).join('').trim() || 'report', at = clean(line);
  return `${[name, at.length > 80 ? `..${at.slice(-78).join('')}` : at.join(''), what].filter(Boolean).join(' - ')}.csv`;
}
