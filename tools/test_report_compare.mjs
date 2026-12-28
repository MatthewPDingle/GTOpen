// REPORTS (web/js/reports.js) on the page's own index.html against a small
// server made up here: equity where a report keeps none, in every view and in
// Compare, and what Compare says differs between two reports.
// node tools/test_report_compare.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
// what this page needs beyond the small one
El.prototype.insertAdjacentElement = function (where, e) { if (where === 'beforebegin') this.before(e); else this.after(e); return e; };
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const $ = id => document.getElementById(id);

const BOARDS = ['AhKd2c', '7s6s5h', 'QdQh3c', 'Jc8d4s'];
const size = { bet: '33,75', raise: '60' }, menu = [size, size, size];
const spot = { board: 'AhKd2c', starting_pot: 6, effective_stack: 97, rake_pct: 0, rake_cap: 0, allin_threshold: 67, add_allin: false, max_raises: 3, range_oop: 'AA', range_ip: 'KK', oop: menu, ip: menu, positions: ['BB', 'BTN'] };
const spots = {
  A: spot, B: { ...spot, effective_stack: 60 },
  C: { ...spot, starting_pot: 10, icm: { payouts: [1, 1] } },
  D: { ...spot, starting_pot: 10, side_gains: [[3, -3], [-3, 3]] },
  W: { ...spot, icm: { payouts: [1] } },
  same: spot, jam: { ...spot, allin_threshold: 40 }, tiny: { ...spot, allin_threshold: { percent: 0.5 } }, added: { ...spot, add_allin: true },
};
const bets = { kind: 'action', actor: 0, street: 0, pot: 6, actions: ['Check', 'Bet 2 (33%)'], kinds: ['check', 'bet'] };
// at the first decision a report has each player's equity, at a later one of the turn or river it has not
const equity = line => (line ? {} : { eq: 0.4, eqr: 1 });
const routes = {
  '/api/version': () => ({ version: '1', server_level: 99 }),
  '/api/reports': () => Object.keys(spots).map(name => ({ name, created: 1766000000, lines: true, complete: true, n_flops: 4, summary: { title: `report ${name}` } })),
  '/api/reports/get': b => ({ name: b.name, spot: spots[b.name], created: 1766000000, lines: true, complete: true, target_pct: 0.35, flops: BOARDS.map(board => ({ board, weight: 12, exploit_pct: 0.3 })) }),
  '/api/reports/lines': b => ({
    history: Array(b.line ? 2 : 1).fill({ ...bets, freqs: [0.6, 0.4], ev: [2, 2], n_flops: 4 }),
    rows: BOARDS.map((board, i) => ({ board, weight: 12, exploit_pct: 0.3, s: { ...bets, freqs: [0.6 - i / 10, 0.4 + i / 10], players: [0, 1].map(() => ({ w: 1, ev: 2, ...equity(b.line) })) } })),
  }),
  '/api/reports/status': () => ({ running: false, queue: [] }),
};
globalThis.fetch = async (url, opt = {}) => {
  const got = await routes[String(url).split('?')[0]]?.(opt.body ? JSON.parse(opt.body) : {});
  return got ? reply(200, got) : reply(404, { error: 'none' });
};

const { initReports } = await import('../web/js/reports.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initReports({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], $(m[2])]));
const failed = [];
initReports({ els, toast() {}, onError: e => failed.push(e), currentSpot: () => ({ ...spot }), villains: () => null, openInBrowse() {}, openLine() {} });
await until('the library is there', () => els.library.querySelector('.report-item'));
const compare = async name => {
  await document.querySelectorAll('#rep-display button').find(b => b.dataset.display === 'compare').click(); await wait(40);
  if (!name) return;
  const pick = $('rep-compare-select');
  pick.value = name;
  await pick.fire('change'); await wait(40);
};
await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === 'A').click(); await wait(40);

// ----- a decision the report keeps no equity for: none is shown, not 0% -----
const seen = async (view, el) => { await document.querySelectorAll('#rep-display button').find(b => b.dataset.display === view).click(); await wait(40); return `${words(el)} ${el.querySelectorAll('[data-tip]').map(e => e.dataset.tip).join(' ')}`; };
const all = async () => {
  const table = await seen('table', els.table), textures = await seen('textures', els.textures), overall = words(els.aggregate);
  await compare('B');
  return { table, textures, overall, both: words(els.compare) };
};
const there = await all();
for (const [view, text] of Object.entries(there)) assert.match(text, view === 'both' ? /EQR 100%/ : /40\.0/, view);
await compare('');
await els.ribbon.querySelectorAll('.hist-chip').find(c => /Check/.test(c.textContent)).click(); await wait(40);
const none = await all();
for (const [view, text] of Object.entries(none)) {
  assert.doesNotMatch(text, /(?<![\d.±])0(\.0+)?%?(?![\d.])|NaN/, view);
  assert.match(text, /2\.00|33\.3%/, `${view} has the EV`);
}
assert.match(none.overall, /BB equity — BB EQR —/);
assert.match(none.table, /Equity: BB — · /);
assert.doesNotMatch(none.both, /equity \d|EQR \d/, 'Compare: no line for a number that is not there');

// A prize EV cannot be divided by the chip pot, even for an older report
// that supplied an EQR, or subtracted from the EV of a cash report.
for (const name of ['C', 'D']) {
  await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === name).click(); await wait(40);
  const prizes = await all();
  assert.match(prizes.overall, /BB equity 40\.0% BB EQR —/);
  assert.match(prizes.table, /2\.00/);
  assert.doesNotMatch(prizes.both, /EQR \d+%|EV % pot|BB EV \d|NaN/);
  assert.match(prizes.both, /BB equity 40\.0%/);
  assert.equal((prizes.both.match(/— —/g) || []).length, BOARDS.length, 'no chip EV or EQR deltas');
}
await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === 'W').click(); await wait(40);
assert.match((await all()).both, /EQR 100%/, 'winner-take-all restores chip EQR');

// ----- what differs is named, the all-in settings too -----
await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === 'A').click(); await wait(40);
for (const [name, says] of [['same', 'Same spot settings'], ['B', 'Differs: stack 97 vs 60'], ['jam', 'Differs: all-in threshold 67% vs 40%'],
  ['tiny', 'Differs: all-in threshold 67% vs 0.5%'], ['added', 'Differs: add all-in off vs on']]) {
  await compare(name);
  assert.equal(words(els.compare.querySelector('.rep-compare-diff')), says);
}

assert.deepEqual(failed, []);
assert.deepEqual(lost, []);
console.log('report compare: ok');
process.exit(0);
