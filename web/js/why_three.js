// WHY with three players: what a bet gains over a check, split by what the two
// others do after it.
//
// "Value" and "bluff" would claim too much here: when one player folds and the
// other calls, both earned the bet its money together. So the server goes by
// who is still in when the replies are over (POST /api/mw/why,
// crates/solver/src/multiway/reasons.rs): both fold, one stays, both stay. For
// each it says how often it happens, what the bet makes then and what a check
// would have made against the same hands. This file turns that into rows,
// colours and words. An opened hand of My Hands and practice show the same
// for the user's own two cards (hand_why.js). No DOM here;
// tools/test_why_three.mjs.

import { GROUPS, MIXES, QUIET, WHY_COLORS, WHY_COST, balanceText, evens, howRarely, kindsOf, listOf, percents, signed, weighing } from './why.js';

/** The ways it can go, by how many stay in, in the order the bars draw them. */
export const WAYS = ['folds', 'one', 'both'];
export const WAY_COLORS = { folds: WHY_COLORS.bluff, one: WHY_COLORS.draw, both: WHY_COLORS.value };

const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const upper = t => t[0].toUpperCase() + t.slice(1);
const lower = t => t[0].toLowerCase() + t.slice(1);
/** An amount with its sign, and none where it rounds to nothing. */
export const amount = x => signed(Math.abs(x) < 0.005 ? 0 : x);

/** The server's reply in the shape readWhy() gives a two-player one. A hand's
 *  `parts` are its numbers for each of `ways`; `nameOf(p)` names a seat. */
export function readSplit(reply, nameOf) {
  const groups = reply?.groups || [];
  const others = groups.length ? [...groups[0].folds, ...groups[0].stays] : [];
  // one of the two was out before the bet: only the other is left to name
  // (a call nobody acts behind goes one way: heads-up with him, or three-way)
  const last = others.length === 1 && groups.length > 1 ? nameOf(others[0]) : null;
  const names = last ? { folds: `${last} folds`, one: `${last} stays` } : { folds: 'Both fold', one: 'Heads-up', both: 'Three-way' };
  const ways = groups.map(({ folds, stays }) => {
    const part = WAYS[stays.length];
    const label = names[part] + (part === 'one' && !last ? ` with ${nameOf(stays[0])}` : '');
    const when = last ? `when ${label}` : part === 'folds' ? 'when both fold' : lower(label);
    return { part, folds, stays, label, when };
  });
  return {
    ways, nameOf, last, base: reply?.base,
    parts: WAYS.filter(part => ways.some(w => w.part === part)),
    label: part => names[part],
    hands: (reply?.hands || []).map(h => ({
      combo: h.combo, c1: h.c1, c2: h.c2, reach: h.reach || 0, bet: h.freq || 0, parts: h.groups?.length ? h.groups : null,
    })),
  };
}

/** The key of the colours, as gainsKey() gives it for two players. */
export function waysKey(why) {
  const note = { folds: 'the pot is won at once', one: why.last ? 'calls or raises' : 'one of them stays in', both: 'both stay in' };
  return why.parts.map(part => ({ part, label: why.label(part), note: note[part] }));
}

/** The way most of a cell's gain comes from, short enough for a cell. (Not
 *  just "folds": that would read as what the hand itself does.) */
export const wayWord = (part, why) => (!part ? '' : part === 'both' ? '3-way' : why.last ? why.label(part) : lower(why.label(part)));

/** The numbers of a way that are about the times it goes that way. */
const OF_WAY = ['raised', 'ev', 'base_ev', 'ahead', 'ties', 'folds_better'];

/** Several hands as one: how often they bet, and each way it can go as the
 *  average of the hands that do (`weighing`). `shares`: where the gains come
 *  from, every hand's own; `gains`, `costs`, `net`: of the ways as averaged. */
export function splitStory(hands, why) {
  const { live, reach, bet, weight } = weighing(hands);
  const total = live.reduce((s, h) => s + weight(h), 0);
  const up = { folds: 0, one: 0, both: 0 };
  const ways = why.ways.map((way, k) => {
    const sum = { often: 0, gain: 0 }, kinds = new Map();
    for (const n of OF_WAY) sum[n] = 0;
    for (const h of live) {
      const g = h.parts[k], w = weight(h) / total;
      sum.often += w * g.often;
      sum.gain += w * g.gain;
      up[way.part] += w * Math.max(0, g.gain);
      for (const n of OF_WAY) sum[n] += w * g.often * (g[n] ?? 0);
      for (const [p, label, x] of g.kinds) {
        const key = `${p} ${label}`;
        if (!kinds.has(key)) kinds.set(key, [p, label, 0]);
        kinds.get(key)[2] += w * g.often * x;
      }
    }
    const share = x => (sum.often > 0 ? x / sum.often : 0);
    for (const n of OF_WAY) sum[n] = share(sum[n]);
    // [player, kind of hand, share of the times], most first
    sum.kinds = [...kinds.values()].map(([p, label, x]) => [p, label, share(x)]).sort((a, b) => b[2] - a[2]);
    return { ...way, ...sum };
  });
  const gained = up.folds + up.one + up.both;
  const shares = Object.fromEntries(WAYS.map(n => [n, gained > 1e-9 ? up[n] / gained : 0]));
  const add = f => ways.reduce((s, w) => s + f(w.gain), 0);
  return {
    bet, combos: reach, any: total > 0, ways, shares,
    main: gained > 1e-9 ? WAYS.reduce((a, b) => (shares[b] > shares[a] ? b : a)) : null,
    gains: add(x => Math.max(0, x)), costs: add(x => Math.min(0, x)), net: add(x => x),
    // what the bet and the check make all in all
    ev: ways.reduce((s, w) => s + w.often * w.ev, 0), base_ev: ways.reduce((s, w) => s + w.often * w.base_ev, 0),
  };
}

const time = x => (x >= 0.995 ? 'every time' : `${Math.round(100 * x)}% of the time`);
/** A raise, a tie or a better hand that folds is not named when it is rarer. */
const SELDOM = 0.05;

/** What the hand is up against when it goes this way, in a few words. */
function standing({ stays, ahead, folds_better: better }) {
  if (!stays.length) return better < 0.005 ? 'no better hand folds' : `a better hand folds ${time(better)}`;
  const who = `ahead${stays.length > 1 ? ' of both' : ''}`;
  return ahead < 0.005 ? `never ${who}` : `${who} ${time(ahead)}`;
}

/** What player `p` has when it goes this way: up to three kinds of hand. */
function holds(way, p) {
  const all = way.kinds.filter(k => k[0] === p);
  const said = all.filter((k, i) => i === 0 || (i < 3 && k[2] >= 0.1));
  const most = said.reduce((s, k) => s + k[2], 0) < 0.9 ? 'mostly ' : '';
  return most + listOf(said.map(k => GROUPS[k[1]]?.[2] || 'other hands'));
}

/** A way in words: whether the hand is ahead or a better one folds, and what
 *  the others stay in or fold with. */
export function wayText(way, nameOf) {
  const { folds, stays } = way;
  const said = [standing(way) + (stays.length && way.ties >= SELDOM ? `, level ${Math.round(100 * way.ties)}%` : '')];
  said.push(stays.length ? stays.map(p => `${nameOf(p)} has ${holds(way, p)}`).join('; ')
    : folds.map(p => `${nameOf(p)} folds ${holds(way, p)}`).join('; '));
  if (way.raised >= SELDOM) said.push(`${stays.length > 1 ? 'somebody' : nameOf(stays[0])} raises ${time(way.raised)}`);
  if (stays.length && folds.length && way.folds_better >= SELDOM) said.push(`${nameOf(folds[0])} folds a better hand ${time(way.folds_better)}`);
  return `${said.map(upper).join('. ')}.`;
}

/** The rows of a split: every way that happens, with its words and the width
 *  of its bar. */
export function wayRows(story, nameOf) {
  const max = Math.max(...story.ways.map(w => Math.abs(w.gain)), 1e-9);
  return story.ways.filter(w => w.often >= 0.005 || Math.abs(w.gain) >= 0.005)
    .map(w => ({ ...w, width: Math.abs(w.gain) / max, text: wayText(w, nameOf) }));
}

/** The rows as a table (HTML): how often it goes each way, what the bet and
 *  the check make then and what that adds, with the words below, and all of it
 *  together where there is more than one. `v`: verbsOf() of the two actions. */
export function waysHtml(story, nameOf, v) {
  const rows = wayRows(story, nameOf), ev = x => amount(x).replace('+', '');
  const row = (label, often, x, gain, bar) => `<b class="l">${esc(label)}</b><span>${often}</span><span>${ev(x.ev)}</span><span>${ev(x.base_ev)}</span>` +
    `<b class="v${gain < 0 ? ' cost' : ''}">${amount(gain)}</b>${bar}`;
  return `<div class="ways"><span class="h l">after the ${v.act}</span><span class="h">happens</span><span class="h">${v.act} makes</span>` +
    `<span class="h">${v.base} makes</span><span class="h">adds</span><span></span>` +
    rows.map(r => row(r.label, `${Math.round(r.often * 100)}%`, r, r.gain,
      `<span class="bar"><i style="width:${(r.width * 100).toFixed(0)}%;background:${r.gain > 0 ? WAY_COLORS[r.part] : WHY_COST}"></i></span>`) +
      `<span class="w">${esc(r.text)}</span>`).join('') +
    (rows.length > 1 ? `<i class="sum"></i>` + row('Together', '', story, story.net, '') : '') + `</div>`;
}

/** One entry per combo, as comboStories() gives them for two players. */
export function splitCombos(hands, why) {
  const all = hands.filter(h => h.parts).map(h => ({ hand: h, ...splitStory([h], why) }));
  const max = Math.max(...all.map(c => Math.max(c.gains, -c.costs)), 1e-9);
  return all.map(c => ({ ...c, width: c.gains / max, type: null }));
}

/** One line per kind of hand, as handTypeRows() gives them for two players:
 *  what brings the most, and what costs the most where that is worth a word. */
export function splitRows(hands, groupOf, why) {
  return kindsOf(hands, groupOf).map(({ hands: hs, ...kind }) => {
    const story = splitStory(hs, why);
    const by = [...story.ways].sort((a, b) => b.gain - a.gain), worst = by[by.length - 1];
    return {
      ...kind, bet: story.bet, quiet: story.bet < QUIET, shares: story.shares, type: null,
      gains: by.slice(0, 2).filter(w => w.gain > 1e-9 && w.gain >= 0.3 * story.gains)
        .map(w => ({ label: `${w.label} ${amount(w.gain)}`, text: standing(w) })),
      cost: -worst.gain >= Math.max(0.005, 0.1 * story.gains) ? { text: `${amount(worst.gain)} ${worst.when}` } : null,
    };
  });
}

/** The last line of the popup: which of the two earns the hand more. A lock,
 *  or a solve that was stopped early, can leave a hand betting at a loss.
 *  `locked`: the decision is locked (by hand, or the player plays as a model),
 *  so it is the lock and no balance that says how often the hand bets. */
export function lastLine(story, hand, v, locked = false) {
  if (locked) {
    const which = evens(story, v.pot) ? `${upper(v.doing)} and ${v.basing} earn ${hand} about the same.`
      : `${upper(story.net > 0 ? v.doing : v.basing)} is better by ${Math.abs(story.net).toFixed(2)}.`;
    return `${which} ${lockNote(v)}`;
  }
  if (story.net >= 0 || story.bet <= MIXES || evens(story, v.pot)) return balanceText(story.bet, story, hand, v);
  return `${upper(v.basing)} is better by ${Math.abs(story.net).toFixed(2)}, though ${hand} ${v.does} ${Math.round(100 * story.bet)}% of the time.`;
}

/** A locked decision: what sets how often a hand bets there. */
export const lockNote = v => `This decision is locked, so the lock sets how often a hand ${v.does}.`;

/** How often it goes each way, over all the bets of `story`. */
export function oftenText(story, why, act) {
  const n = percents(WAYS.map(part => story.ways.filter(w => w.part === part).reduce((s, w) => s + w.often, 0)));
  return why.last ? `After the ${act} ${why.last} folds ${n[0]}% of the time.`
    : `After the ${act} both fold ${n[0]}% of the time, one stays in ${n[1]}% and both stay in ${n[2]}%.`;
}

/** What is compared with what, for a "?". */
export const splitTip = v => `Every way it can go after the ${v.act} is priced on its own: what the ${v.act} makes then, and what a ${v.base} ` +
  `would have made against the same hands. The difference, counted by how often it happens, is what that way adds. Together they are exactly what ` +
  `${v.doing} earns a hand more than ${v.basing}, with its best play after either. Ahead means on the board as it lies now.`;

/** The range hardly ever takes one of the two actions compared, so the play
 *  behind it was never solved, and with three players it is not worked out on
 *  the side: what to say then, null when both are played. `rare`: rareLines()
 *  of the two; `picked`: the bet was picked on its tile. */
export function unsolvedNote(rare, base, who, v, picked) {
  if (!rare.length) return null;
  const bet = rare.find(r => r.action !== base);
  if (bet && !picked) return `${who} ${v.does} ${howRarely(bet.share)} here, so there is no ${v.act} to explain.`;
  return `${who} ${bet ? `makes this ${v.act}` : `${v.base}s`} ${howRarely((bet || rare[0]).share)} here, so the solve never learned the play after it. ` +
    `With three players WHY cannot explain ${bet ? `this ${v.act}` : `the ${v.act}`} yet.`;
}
