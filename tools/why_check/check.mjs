// Holds WHY's words against the cards and the solve, over every spot of a
// why_check run:
//   node tools/why_check/check.mjs OUT [first] [last] [--list]
// Each line of each block names kinds of the other player's hands and says
// something of them ("called by quads, with a bigger pot for when it
// improves"). For every kind named, this looks at the holdings themselves:
// whether they are behind or ahead as the line says, whether they give the
// reply it says, and whether the money comes about the way it says. Prints
// how many of the names are untrue, by line and by reason (`--list`: each).
import { readFileSync } from 'node:fs';
import { blocks, asText } from './read.mjs';
import { facts } from './facts.mjs';
import { GROUPS, SAME_HAND, storyGroup } from '../../web/js/why.js';
import { MADE_ORDER, DRAW_ORDER } from '../../web/js/classify.js';

const sum = xs => xs.reduce((s, x) => s + x, 0);
const NAME = new Map([...GROUPS.map((g, i) => [g[2], i]), ['the same hand', SAME_HAND]]);
const RULES = [
  // [the words, what they say of the hands named]
  [/^called by better: (.*)$/, { reply: 'call', side: -1 }],
  [/^(called|raised|called or raised) by (.*?), with a bigger pot for when it (?:hits|improves)$/, { side: -1, gain: true, how: 'wins' }],
  [/^(called|raised|called or raised) by (.*?), which folds? to a (?:later bet|raise back)$/, { side: -1, gain: true, how: 'takes' }],
  [/^(called|raised|called or raised) by (.*?), and wins a bigger pot when it (?:hits|improves) or (?:they fold|it folds) later$/, { side: -1, gain: true, how: 'both' }],
  [/^called by (.*?), and still loses less than after a .*$/, { reply: 'stay', side: -1, how: 'less' }],
  [/^(called|raised|called or raised) by (.*?), and loses less than after a .*$/, { side: -1, gain: true, how: 'less' }],
  [/^loses less to (.*?) than after a .*$/, { reply: 'stay', side: -1, how: 'less' }],
  [/^(called|raised|called or raised) by (.*?), and splits (?:the|a bigger) pot$/, { side: 0 }],
  [/^called by (.*?), which pays? more after a .*$/, { reply: 'call', side: 1, also: 0, how: 'pays less' }],
  [/^called by (.*?), and (?:the bigger pot costs it later|has to fold a bigger pot later|loses a bigger pot when (?:they get|it gets) there)$/, { reply: 'call', side: 1, also: 0 }],
  [/^called by (.*?), and still (?:comes out ahead|does better than after a .*)$/, { reply: 'stay', side: -1 }],
  [/^called by (.*?): the split pot pays more rake$/, { reply: 'call', side: 0 }],
  [/^raised by worse: (.*?), and has to fold$/, { reply: 'raise', side: 1, gives: [0.8, 1] }],
  [/^raised by worse: (.*?), and sometimes has to fold$/, { reply: 'raise', side: 1, gives: [0.2, 0.8] }],
  [/^raised by worse: (.*)$/, { reply: 'raise', side: 1 }],
  [/^(called|called or raised) by (.*)$/, { side: 1, gain: true }],
  [/^raised by (.*?), and has to fold$/, { reply: 'raise', gives: [0.8, 1] }],
  [/^raised by (.*?), and sometimes has to fold$/, { reply: 'raise', gives: [0.2, 0.8] }],
  [/^raised by (.*)$/, { reply: 'raise' }],
  [/^folds out (.*?), which pays? more after a .*$/, { reply: 'fold' }],
  [/^folds out (.*?)(?:, which would split the pot| before it can bluff or split the pot)$/, { reply: 'fold', side: 0 }],
  [/^folds out (.*?) before a free card$/, { reply: 'fold', side: 1, how: 'outs' }],
  [/^folds out (.*?) before (?:they|it) can bluff(?: or catch up)?$/, { reply: 'fold', side: 1 }],
  [/^folds out (.*)$/, { reply: 'fold', side: -1, also: 0 }],
  [/^beats (.*)$/, { side: 1 }],
  [/^(?:behind or level with|behind|level with) (.*?) now, but catches up or makes (?:it|them) fold often enough$/, { side: -1, how: 'both' }],
  [/^(?:behind or level with|behind|level with) (.*?) now, (?:wins|catches up) often enough(?: later)?$/, { side: -1, how: 'wins' }],
  [/^(?:behind or level with|behind|level with) (.*?) now, but (?:they fold|it folds) to a later bet often enough$/, { side: -1, how: 'takes' }],
  [/^ahead of (.*?) now, (?:loses|has to fold) to (?:them|it) later$/, { side: 1 }],
  [/^loses to (.*)$/, { side: -1 }],
  [/^splits the pot with (.*)$/, { side: 0 }],
];

/** The kinds a line names, and what it says of them. */
export function claims(text) {
  for (const [words, says] of RULES) {
    const m = words.exec(text);
    if (!m) continue;
    // "called by", "raised by" or both: which of the two the hands do
    const reply = says.reply ?? { called: 'call', raised: 'raise', 'called or raised': 'stay' }[m[1]];
    const named = m[m.length - 1].split(/, | and /).map(n => {
      const [, some, side, name] = /^(most |half the |some )?(better |weaker )?(.*)$/.exec(n);
      return { some: some?.trim(), side: side?.trim(), group: NAME.get(name) };
    });
    return { ...says, reply, named };
  }
  throw new Error(`no rule for the words: ${text}`);
}

/** What is untrue in one line, as [kind, reason] per name. `x`: facts() of the comparison. */
export function untrue(row, x) {
  if (row.part === 'rest') return [];
  const c = claims(row.text), out = [];
  if (row.part === 'denial') { c.side = 1; delete c.also; }
  if (row.part === 'pot') { delete c.side; delete c.also; }
  let gives = 0, meets = 0;
  const groupOf = p => storyGroup({ made: MADE_ORDER[p.kind >> 3], draw: DRAW_ORDER[p.kind & 7] });
  for (const { group, side, some } of c.named) {
    if (group === undefined) { out.push(['?', 'a name nobody has']); continue; }
    const want = side === 'better' ? -1 : side === 'weaker' ? 1 : c.side;
    // the hands of the kind that are on the side the line says
    const kind = x.pieces.filter(p => (group === SAME_HAND ? p.now === 0 || p.level : groupOf(p) === group));
    const on = kind.filter(p => group === SAME_HAND || want === undefined || p.now === want || (c.also !== undefined && p.now === c.also));
    const name = group === SAME_HAND ? 'the same hand' : GROUPS[group][2];
    if (!on.length) { out.push([name, want > 0 ? 'none is behind now' : 'none is ahead now']); continue; }
    // how the money comes about against them, over the replies the line is about
    const by = [0, 0, 0, 0, 0], brings = { fold: 0, call: 0, raise: 0 };
    let does = 0, held = 0;
    for (const p of on) {
      const all = sum(p.base.map(e => e.often));
      held += p.share;
      x.replies.forEach((r, k) => {
        const f = all > 0 ? sum(p.after[k].map(e => e.often)) / all : 0;
        brings[r] += sum(p.after[k].map(e => e.bb)) - f * sum(p.base.map(e => e.bb));
        if (c.reply && !(c.reply === 'stay' ? r !== 'fold' : r === c.reply)) return;
        does += f * p.share;
        gives += p.after[k][3].often;
        meets += sum(p.after[k].map(e => e.often));
        p.after[k].forEach((e, n) => { by[n] += e.bb - f * p.base[n].bb; });
      });
    }
    if (c.reply && does < 0.02 * held && does < 0.002) { out.push([name, `hardly ever ${c.reply}s`]); continue; }
    const part = held > 0 ? does / held : 0, band = { most: [0.6, 0.97], 'half the': [0.3, 0.7], some: [0, 0.4] }[some];
    if (band && !(part >= band[0] && part <= band[1])) out.push([name, `not "${some}" of them: ${Math.round(100 * part)}%`]);
    // a gain that says "called by" of hands whose raises bring it, or the
    // other way round
    if (c.gain && c.reply === 'call' && brings.raise > 3 * Math.max(brings.call, 0)) { out.push([name, 'it is their raises that bring it']); continue; }
    if (c.gain && c.reply === 'raise' && brings.call > 3 * Math.max(brings.raise, 0)) { out.push([name, 'it is their calls that bring it']); continue; }
    if (!c.how) continue;
    const [wins, takes, splits, folds, loses] = by, shows = wins + splits, less = folds + loses;
    if (c.how === 'wins' && on.every(p => p.wins === 0)) out.push([name, 'can never be outdrawn']);
    else if (c.how === 'wins' && less > Math.max(shows, takes)) out.push([name, 'only loses less to them']);
    else if (c.how === 'wins' && takes > shows) out.push([name, 'they fold later, it does not win']);
    else if (c.how === 'both' && (less > shows + takes || (on.every(p => p.wins === 0) && !(takes > 0)))) out.push([name, 'only loses less to them']);
    else if (c.how === 'takes' && !(takes > shows)) out.push([name, 'they do not fold later']);
    else if (c.how === 'less' && !(less > 0)) out.push([name, 'does not lose less']);
    else if (c.how === 'outs' && on.every(p => p.wins === 1)) out.push([name, 'can never catch up']);
    else if (c.how === 'pays less' && !(shows + takes < 0)) out.push([name, 'does not pay more the other way']);
  }
  if (c.gives && meets > 0 && !(gives / meets >= c.gives[0] - 0.15 && gives / meets <= c.gives[1] + 0.15)) out.push(['the raise', `it folds to it ${Math.round((100 * gives) / meets)}% of the time`]);
  return out;
}

/** The spots of a run with their facts. */
export function* spots(dir, first, last) {
  let game = null, seen;
  for (const b of blocks(dir, first, last)) {
    if (game !== b.game) {
      const g = JSON.parse(readFileSync(`${dir}/hands-${b.game}.json`, 'utf8'));
      seen = facts(dir, b.game, (h, d) => ({ combo: g.hands[h].combo, board: g.hands[h].decisions[d].board.join('') }));
      game = b.game;
    }
    const x = seen.get(`${b.hand}.${b.decision}.${b.base}.${b.target}`);
    if (x) yield [b, x];
  }
}

if (process.argv[1]?.endsWith('check.mjs')) {
  const [dir, first = 0, last = 1e9] = process.argv.slice(2).filter(a => !a.startsWith('--'));
  const count = new Map();
  let names = 0, bad = 0, lines = 0, badLines = 0, all = 0, badBlocks = 0;
  for (const [b, x] of spots(dir, +first, +last)) {
    all++;
    let wrong = 0;
    for (const r of b.why.rows) {
      const u = untrue(r, x);
      lines++; names += claims(r.text).named.length; bad += u.length; badLines += u.length > 0; wrong += u.length;
      for (const [, why] of u) count.set(`${r.label}: ${why}`, (count.get(`${r.label}: ${why}`) || 0) + 1);
      if (u.length && process.argv.includes('--list')) console.log(`${asText(b).split('\n')[0]}\n    ${r.label} ${r.amount.toFixed(2)}  ${r.text}\n    ! ${u.map(y => y.join(': ')).join('; ')}`);
    }
    badBlocks += wrong > 0;
  }
  console.log(`${all} blocks, ${lines} lines, ${names} names of hands`);
  console.log(`untrue: ${bad} names, in ${badLines} lines of ${badBlocks} blocks`);
  for (const [k, n] of [...count].sort((a, b) => b[1] - a[1])) console.log(`  ${String(n).padStart(5)}  ${k}`);
}
