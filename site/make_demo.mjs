// Writes site/public/demo.json, the solved spot on gtopen.org's first screen.
// Open BTN vs BB on Qs Th 6h in a running GTOpen (docs/agents/website.md), then:
//   node site/make_demo.mjs [http://127.0.0.1:3737]
import { writeFileSync } from 'node:fs';
import { cellInfo, cellCombos, comboIndex, cardFromString } from '../web/js/cards.js';
import { classify } from '../web/js/classify.js';
import { WHY_COLORS, storyGroup, readWhy, cellStory, rangeStory, betType, typeLabel, sortOfGroups, verbsOf } from '../web/js/why.js';

const app = process.argv[2] || 'http://127.0.0.1:3737';
const ask = async (path, body) => {
  const r = await fetch(app + path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  if (!r.ok) throw new Error(`${path}: ${await r.text()}`);
  return r.json();
};
const round = x => Math.round(x * 1000) / 1000;
const action = i => ({ type: 'action', index: i });

// the app's colors for these actions (ACTION_COLORS and BET_SHADES in browse.js)
const COLORS = { fold: '#4a78c8', check: '#5ca75f', call: '#5ca75f' };
const betColor = share => (share < 0.5 ? '#e8484c' : share < 1.01 ? '#c24345' : '#a23a3c');

// WHY's seven gains, as the five the page has room to name
const REASONS = [
  ['Value', ['value']], ['Bluff', ['bluff', 'later']], ['Denies equity', ['denial']], ['Can improve', ['draw']], ['Other', ['block', 'split']],
];
const reasonShares = shares => REASONS.map(([, parts]) => round(parts.reduce((s, p) => s + shares[p], 0)));

async function decision(name, path, withWhy) {
  const node = await ask('/api/node', { path });
  const me = node.player, hands = node.players[me].hands;
  const byCombo = new Map(hands.map((h, i) => [comboIndex(h.c1, h.c2), i]));
  const cells = Array.from({ length: 169 }, (_, i) => cellCombos(cellInfo(Math.floor(i / 13), i % 13)));
  const actions = node.actions.map(a => {
    const name = a.kind[0].toUpperCase() + a.kind.slice(1);
    if (COLORS[a.kind]) return { name, color: COLORS[a.kind] };
    return { name: `${name}${a.kind === 'raise' ? ' to' : ''} ${a.amount.toFixed(1)} bb`, color: betColor(a.amount / node.pot) };
  });

  let why = null, groups = null;
  if (withWhy) {
    const board = node.board.map(cardFromString);
    const cats = p => node.players[p].hands.map(h => classify(board, h.c1, h.c2, h.eq));
    groups = cats(me).map(storyGroup);
    const target = node.actions.length - 1;
    const reply = await ask('/api/why', { path, target, groups: cats(1 - me).map(storyGroup) });
    why = readWhy(reply);
    why.verbs = verbsOf(node.actions[target], node.actions[why.base]);
    why.at = new Map(why.hands.map(h => [comboIndex(h.c1, h.c2), h]));
  }

  const mean = (list, value, weight) => {
    let n = 0, d = 0;
    for (const h of list) if (value(h) != null) { n += value(h) * weight(h); d += weight(h); }
    return d > 0 ? n / d : 0;
  };
  const played = (list, k) => mean(list, h => h.strategy[k], h => h.reach);

  const out = cells.map(combos => {
    const list = combos.map(([a, b]) => hands[byCombo.get(comboIndex(a, b))]).filter(h => h && h.reach > 0.001);
    if (!list.length) return null;
    const dealt = combos.filter(([a, b]) => !node.board.some(c => [a, b].includes(cardFromString(c)))).length;
    const cell = {
      here: round(list.reduce((s, h) => s + h.reach, 0) / dealt),
      play: actions.map((_, k) => round(played(list, k))),
      ev: round(mean(list, h => h.ev, h => h.reach * h.valid)),
    };
    if (cell.here < 0.02) return null;
    if (why) {
      const mine = combos.map(([a, b]) => why.at.get(comboIndex(a, b))).filter(Boolean);
      const story = cellStory(mine);
      if (story.any && story.bet >= 0.02) {
        const sort = sortOfGroups(new Set(combos.map(([a, b]) => groups[byCombo.get(comboIndex(a, b))]).filter(g => g !== undefined)));
        const type = betType(story.parts, { told: why.told, base: why.verbs.base, size: why.verbs.size, sort });
        cell.bets = round(story.bet);
        cell.why = reasonShares(story.shares);
        cell.kind = typeLabel(type, why.verbs);
      }
    }
    return cell;
  });
  const spot = { name, actions, total: actions.map((_, k) => round(played(hands, k))), hands: out };
  if (why) Object.assign(spot, { why: reasonShares(rangeStory(why.hands).shares), bet: actions.at(-1).name });
  return spot;
}

const spots = [
  await decision('BB acts first', []),
  await decision('BTN after a check', [action(0)], true),
  await decision('BB facing a big bet', [action(0), action(2)]),
];
const reasons = REASONS.map(([name, [part]]) => ({ name, color: WHY_COLORS[part] }));
const file = new URL('public/demo.json', import.meta.url);
writeFileSync(file, JSON.stringify({ reasons, spots }));
console.log(spots.map(s => `${s.name}: ${s.actions.map((a, k) => `${a.name} ${s.total[k]}`).join(', ')}`).join('\n'));
