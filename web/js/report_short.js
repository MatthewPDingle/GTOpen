// REPORTS "In short": a report's main points at one decision, in words.
//
// Everything here is worked out from numbers the report already holds for
// that decision: each flop's action frequencies, the acting player's EV and
// the hand classes. Nothing is solved again, so it works on any report with
// a strategy at the point being read. No DOM here; tools/test_report_short.mjs.
//
// A line is a list of pieces the page turns into text and links:
//   ['t', text]            plain words
//   ['b', text]            words to stress
//   ['tex', key, text]     a kind of flop (textures.js key): click = filter
//   ['board', 'AcKd4h']    one flop: click = pick it

import { texOf } from './textures.js';
import { MADE_ORDER } from './classify.js';
import { GROUPS } from './why.js';

/** Kinds of flop the lines compare, with their name inside a sentence. The
 *  keys are the REPORTS flop filters', so a name can switch its filter on. */
export const FLOP_KINDS = [
  ['acehigh', 'ace-high'], ['broadway', 'king- and queen-high'], ['mid', 'jack- to nine-high'],
  ['low', 'low'], ['paired', 'paired'], ['mono', 'monotone'], ['twotone', 'two-tone'],
  ['rainbow', 'rainbow'], ['connected', 'connected'],
];

/** A kind of flop needs this many flops, and this share of the report's, to be named. */
export const MIN_FLOPS = 3;
export const MIN_SHARE = 0.05;
/** Two kinds of flop are worth a line when they differ by this much (0..1). */
export const MIN_SPREAD = 0.08;
/** A hand class under this share of the range is left out. */
export const MIN_CLASS = 0.02;

const pct = x => `${Math.round(100 * x)}%`;
const HAND_NAMES = new Map(GROUPS.map(g => [g[0], g[2]]));
const handName = key => HAND_NAMES.get(key) || String(key).replace(/_/g, ' ');

/** What an action is called inside a sentence: "the 75% bet", "a check". */
export function actionName(label, kind) {
  if (kind === 'check') return 'a check';
  if (kind === 'call') return 'a call';
  if (kind === 'fold') return 'a fold';
  if (/^all-?in/i.test(label)) return 'the all-in';
  const share = (/\((\d+(?:\.\d+)?)%\)/.exec(label) || [])[1];
  const amount = (/[\d.]+/.exec(label) || [])[0];
  const noun = kind === 'raise' ? 'raise' : 'bet';
  return share ? `the ${share}% ${noun}` : amount ? `the ${noun} to ${amount}` : `the ${noun}`;
}
/** The same action as a short tag: "check", "33% bet". */
const actionTag = (label, kind) => actionName(label, kind).replace(/^(a|the) /, '');

function weighted(items, value, weight) {
  let total = 0, sum = 0;
  for (const it of items) { const w = weight(it); total += w; sum += w * value(it); }
  return total > 0 ? sum / total : 0;
}

/**
 * The lines for one decision. `rows`: the report's flops at that decision
 * ({board, weight, strat: {actor, actions, kinds, freqs, w}, players: [{ev, w,
 * cats}], pot}); flops with no strategy are skipped. `names`: the two
 * players' names. Returns null when no flop has a decision here.
 */
export function inShort(rows, { names = ['OOP', 'IP'], chipEv = true } = {}) {
  const live = rows.filter(r => r.strat && r.strat.freqs?.length);
  if (live.length < 2) return null;
  const st0 = live[0].strat;
  const actor = st0.actor, who = names[actor] || (actor ? 'IP' : 'OOP');
  const kinds = st0.kinds, labels = st0.actions, na = kinds.length;
  const same = live.filter(r => r.strat.freqs.length === na);
  const wf = r => (r.weight || 1) * (r.strat.w ?? 1);
  const wp = r => (r.weight || 1) * (r.players?.[actor]?.w ?? 1);
  const freq = (set, a) => weighted(set, r => r.strat.freqs[a] || 0, wf);
  const avg = kinds.map((_, a) => freq(same, a));

  const iCheck = kinds.indexOf('check'), iCall = kinds.indexOf('call'), iFold = kinds.indexOf('fold');
  const aggr = kinds.map((k, a) => (k === 'bet' || k === 'raise') ? a : -1).filter(a => a >= 0);
  const aggrOf = (set) => aggr.reduce((s, a) => s + freq(set, a), 0);
  const verb = kinds.includes('raise') && !kinds.includes('bet') ? 'raises' : 'bets';
  const lines = [];

  // ----- how often -----
  {
    const line = [];
    const total = aggr.reduce((s, a) => s + avg[a], 0);
    if (iCheck >= 0) {
      line.push(['t', `${who} ${verb} `], ['b', pct(total)], ['t', ` of the time and checks ${pct(avg[iCheck])}.`]);
    } else {
      const bits = [];
      if (iFold >= 0) bits.push(`folds ${pct(avg[iFold])}`);
      if (iCall >= 0) bits.push(`calls ${pct(avg[iCall])}`);
      if (aggr.length) bits.push(`raises ${pct(total)}`);
      const text = bits.length > 1 ? `${bits.slice(0, -1).join(', ')} and ${bits[bits.length - 1]}` : bits[0] || '';
      line.push(['t', `${who} ${text}.`]);
    }
    if (aggr.length >= 2 && total > 0.05) {
      const by = aggr.slice().sort((a, b) => avg[b] - avg[a]);
      line.push(['t', ' The usual size is '], ['b', `${actionName(labels[by[0]], kinds[by[0]])} (${pct(avg[by[0]])})`],
        ['t', `, ahead of ${actionName(labels[by[1]], kinds[by[1]])} (${pct(avg[by[1]])}).`]);
    }
    lines.push({ key: 'often', parts: line, view: 'chart' });
  }

  // ----- by kind of flop -----
  const need = Math.max(MIN_FLOPS, Math.ceil(MIN_SHARE * same.length));
  const groups = FLOP_KINDS.map(([key, name]) => {
    const set = same.filter(r => texOf(r.board)[key]);
    return { key, name, set, n: set.length };
  }).filter(g => g.n >= need && g.n < same.length);
  /** The kinds of flop where `value` is highest and lowest, when they differ enough. */
  const extremes = (value, spread = MIN_SPREAD) => {
    if (groups.length < 2) return null;
    const scored = groups.map(g => ({ ...g, x: value(g.set) })).sort((a, b) => b.x - a.x);
    const top = scored[0], low = scored[scored.length - 1];
    return top.x - low.x >= spread ? { top, low } : null;
  };
  const flopsOf = g => ['tex', g.key, `${g.name} flops`];

  if (aggr.length >= 2) {
    const big = aggr[aggr.length - 1];
    const e = extremes(set => freq(set, big));
    if (e) {
      lines.push({ key: 'size', parts: [
        ['t', `${cap(actionName(labels[big], kinds[big]))} is used most on `], flopsOf(e.top), ['t', ` (${pct(e.top.x)}) and least on `],
        flopsOf(e.low), ['t', ` (${pct(e.low.x)}).`],
      ] });
    }
  }
  {
    // the quiet action: a check when there is one, else a fold
    const quiet = iCheck >= 0 ? iCheck : iFold;
    const word = iCheck >= 0 ? 'checks' : 'folds';
    const e = quiet >= 0 ? extremes(set => freq(set, quiet)) : null;
    if (e) {
      lines.push({ key: 'quiet', parts: [
        ['t', `${who} ${word} most on `], flopsOf(e.top), ['t', ` (${pct(e.top.x)}) and least on `],
        flopsOf(e.low), ['t', ` (${pct(e.low.x)}).`],
      ] });
    }
  }

  // ----- by kind of hand -----
  {
    const acc = MADE_ORDER.map(() => ({ w: 0, f: new Array(na).fill(0) }));
    for (const r of same) {
      const list = r.players?.[actor]?.cats?.made;
      if (!list) continue;
      list.forEach((c, k) => {
        if (!acc[k] || !c.freqs || !(c.w > 0)) return;
        const w = (r.weight || 1) * c.w;
        acc[k].w += w;
        c.freqs.forEach((x, a) => { if (a < na) acc[k].f[a] += w * x; });
      });
    }
    const total = acc.reduce((s, a) => s + a.w, 0);
    const hands = MADE_ORDER.map((key, k) => ({ key, name: handName(key), share: total > 0 ? acc[k].w / total : 0, f: acc[k].f.map(x => x / (acc[k].w || 1)) }))
      .filter(h => h.share >= MIN_CLASS);
    if (hands.length >= 3) {
      const parts = [['t', 'By hand: ']];
      const strong = aggr.length ? aggr[aggr.length - 1] : -1;
      let said = false;
      if (strong >= 0) {
        const by = hands.slice().sort((a, b) => b.f[strong] - a.f[strong]);
        if (by[0].f[strong] - avg[strong] >= 0.05) {
          parts.push(['t', `${actionName(labels[strong], kinds[strong])} comes most from `], ['b', by[0].name], ['t', ` (${pct(by[0].f[strong])})`]);
          if (by[1].f[strong] - avg[strong] >= 0.05) parts.push(['t', ' and '], ['b', by[1].name], ['t', ` (${pct(by[1].f[strong])})`]);
          parts.push(['t', '.']);
          said = true;
        }
      }
      const quiet = iCheck >= 0 ? iCheck : iFold;
      if (quiet >= 0) {
        const by = hands.slice().sort((a, b) => b.f[quiet] - a.f[quiet]);
        if (by[0].f[quiet] - avg[quiet] >= 0.05) {
          parts.push(['t', `${said ? ' ' : ''}${iCheck >= 0 ? 'Checks' : 'Folds'} come most from `], ['b', by[0].name], ['t', ` (${pct(by[0].f[quiet])}).`]);
          said = true;
        }
      }
      if (said) lines.push({ key: 'hands', parts, view: 'hands' });
    }
  }

  // Prizes and side games change what winning a pot is worth.
  if (chipEv) {
    const share = set => weighted(set, r => (r.pot > 0 ? (r.players?.[actor]?.ev || 0) / r.pot : 0), wp);
    const e = same.every(r => r.pot > 0) ? extremes(share, 0.03) : null;
    if (e) {
      lines.push({ key: 'ev', parts: [
        ['t', `${who} does best on `], flopsOf(e.top), ['t', ` (${pct(e.top.x)} of the pot) and worst on `],
        flopsOf(e.low), ['t', ` (${pct(e.low.x)}).`],
      ] });
    }
  }

  // ----- flops that play unlike the rest -----
  {
    const odd = same.map(r => {
      let d = 0, best = 0;
      for (let a = 0; a < na; a++) {
        const x = (r.strat.freqs[a] || 0) - avg[a];
        d += Math.abs(x);
        if (x > (r.strat.freqs[best] || 0) - avg[best]) best = a;
      }
      return { r, d, best };
    }).filter(o => o.d >= 0.3).sort((a, b) => b.d - a.d).slice(0, 3);
    if (odd.length) {
      const parts = [['t', odd.length > 1 ? 'Flops that stand out: ' : 'The flop that stands out: ']];
      odd.forEach((o, i) => {
        if (i) parts.push(['t', ', ']);
        parts.push(['board', o.r.board], ['t', ` ${actionTag(labels[o.best], kinds[o.best])} ${pct(o.r.strat.freqs[o.best])}`]);
      });
      parts.push(['t', '.']);
      lines.push({ key: 'odd', parts });
    }
  }

  return { who, flops: same.length, lines };
}

function cap(s) { return s ? s[0].toUpperCase() + s.slice(1) : s; }

/** A line as plain text (screen readers, tests). */
export function lineText(line) {
  return line.parts.map(p => p[0] === 'tex' ? p[2] : p[0] === 'board' ? p[1] : p[1]).join('');
}
