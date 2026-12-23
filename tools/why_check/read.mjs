// Every WHY block of a why_check run, in the words the page shows, as text:
//   node tools/why_check/read.mjs OUT [first] [last] [--json]
// OUT holds the hands-<n>.json files of crates/server/src/why_check_tests.rs.
// The words come from the page's own web/js files, so a change there shows
// here at once, without solving anything again.
import { readFileSync, readdirSync } from 'node:fs';
import { decisionWhys } from '../../web/js/hand_why.js';

const cards = s => s.match(/../g);

/** The blocks of a run: one per comparison, with what a reader needs to judge it. */
export function blocks(dir, first = 0, last = 1e9) {
  const out = [];
  const games = readdirSync(dir).map(f => /^hands-(\d+)\.json$/.exec(f)?.[1]).filter(Boolean)
    .map(Number).filter(n => n >= first && n <= last).sort((a, b) => a - b);
  for (const n of games) {
    const g = JSON.parse(readFileSync(`${dir}/hands-${n}.json`, 'utf8'));
    g.hands.forEach((h, i) => h.decisions.forEach((d, k) => {
      for (const w of decisionWhys(d, cards(h.combo))) {
        out.push({
          game: n, hand: i, decision: k, base: Math.min(w.other, d.chosen), target: Math.max(w.other, d.chosen),
          pot_type: g.pot_type, seats: g.seats, hero: h.hero, combo: h.combo, board: d.board.join(''), pot: d.pot,
          stack: g.stack, chosen: d.actions[d.chosen].label, actions: d.actions.map(a => a.label), mix: d.mine, eq: d.eq,
          evs: d.evs, why: w, d,
        });
      }
    }));
  }
  return out;
}

const pct = x => `${Math.round(100 * (x || 0))}%`;

export function asText(b) {
  const w = b.why, me = b.seats[b.hero], other = b.seats[1 - b.hero];
  const head = `[${b.game}.${b.hand}.${b.decision}] ${b.pot_type} · ${me} (${b.hero ? 'last' : 'first'} to act) ${b.combo} vs ${other} · ${b.board} · pot ${b.pot.toFixed(1)} · equity ${pct(b.eq)}`
    + `\n  solve: ${b.actions.map((a, i) => `${a} ${pct(b.mix?.[i])}`).join(' · ')}`;
  const rows = w.rows.map(r => `    ${r.label.padEnd(13)} ${(r.amount > 0 ? '+' : '−') + Math.abs(r.amount).toFixed(2)}  ${r.text}`);
  return `${head}\n  WHY ${w.head}${w.type ? ` [${w.type}]` : ''}\n${rows.join('\n')}\n    net ${w.net >= 0 ? '+' : '−'}${Math.abs(w.net).toFixed(2)}  ${w.foot}`;
}

if (process.argv[1]?.endsWith('read.mjs')) {
  const [dir, first = 0, last = 1e9] = process.argv.slice(2).filter(a => !a.startsWith('--'));
  const all = blocks(dir, +first, +last);
  if (process.argv.includes('--json')) console.log(JSON.stringify(all.map(({ d, ...b }) => b)));
  else console.log(all.map(asText).join('\n\n'));
}
