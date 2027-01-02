// REPORTS (web/js/reports.js) on the page's own index.html against a small
// server made up here: equity where a report keeps none, in every view and in
// Compare, what Compare says differs between two reports, and a report of
// another number of players opened while two are compared.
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
const three = { board: 'AhKd2c', starting_pot: 9, stacks: [97, 97, 97], ranges: ['AA', 'KK', 'QQ'], seats: ['BB', 'CO', 'BTN'], rake_pct: 0, rake_cap: 0, allin_threshold: 67, add_allin: false, max_raises: 3, sizes: menu };
const spots = {
  A: spot, B: { ...spot, effective_stack: 60 },
  C: { ...spot, starting_pot: 10, icm: { payouts: [1, 1] } },
  D: { ...spot, starting_pot: 10, side_gains: [[3, -3], [-3, 3]] },
  W: { ...spot, icm: { payouts: [1] } },
  same: spot, jam: { ...spot, allin_threshold: 40 }, tiny: { ...spot, allin_threshold: { percent: 0.5 } }, added: { ...spot, add_allin: true },
  T: three, U: { ...three, stacks: [60, 97, 97] }, sameT: three,
  own: { ...three, sizes: undefined, seat_sizes: [[size, size, size], [{ bet: '50', raise: '' }, size, size], menu] },
  low: { ...three, starting_pot: 12 }, P: { ...three, icm: { payouts: [2, 1] } }, S: { ...three, side_gains: [[2, -1, -1], [-1, 2, -1], [-1, -1, 2]] },
};
// reports of a server that knows what winning the pot is worth; of a prize for 7-2 it knows that not
Object.assign(spots, { C99: spots.C, D99: spots.D, P99: spots.P, S99: spots.S, seven99: { ...spot, starting_pot: 10, seven_deuce: { gain: 15, pay: 5 } } });
const by = name => (name.endsWith('99') ? { eqr_worth: true } : {});
const players = name => (spots[name].ranges ? 3 : 2);
const kind = name => (players(name) === 3 ? { kind: 'three' } : {});
const bets = { kind: 'action', actor: 0, street: 0, pot: 6, actions: ['Check', 'Bet 2 (33%)'], kinds: ['check', 'bet'] };
// at the first decision a report has each player's equity, at a later one of the turn or river it has not
const equity = line => (line ? {} : { eq: 0.4, eqr: 1 });
// in one report the first player is drawing dead on the first flop, and has 1% on the second
const thin = [{ eq: 0 }, { eq: 0.01, eqr: 3 }];
const routes = {
  '/api/version': () => ({ version: '1', server_level: 99 }),
  '/api/reports': () => Object.keys(spots).map(name => ({ name, created: 1766000000, lines: true, complete: true, n_flops: 4, ...kind(name), summary: { title: `report ${name}` } })),
  '/api/reports/get': b => ({ name: b.name, spot: spots[b.name], created: 1766000000, lines: true, complete: true, target_pct: 0.35, ...kind(b.name), ...by(b.name), flops: BOARDS.map(board => ({ board, weight: 12, exploit_pct: 0.3 })) }),
  '/api/reports/lines': b => ({
    history: Array(b.line ? 2 : 1).fill({ ...bets, freqs: [0.6, 0.4], ev: Array(players(b.name)).fill(2), n_flops: 4 }),
    rows: BOARDS.map((board, i) => ({ board, weight: 12, exploit_pct: 0.3, s: { ...bets, freqs: [0.6 - i / 10, 0.4 + i / 10], players: Array.from({ length: players(b.name) }, () => ({ w: 1, ev: 2, ...equity(b.line) })).map((x, p) => (b.name === 'low' && !p ? { ...x, eqr: undefined, ...(thin[i] || { eqr: 1 }) } : x)) } })),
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
const open = async name => { await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === name).click(); await wait(40); };
const compare = async name => {
  await document.querySelectorAll('#rep-display button').find(b => b.dataset.display === 'compare').click(); await wait(40);
  if (!name) return;
  const pick = $('rep-compare-select');
  pick.value = name;
  await pick.fire('change'); await wait(40);
};

// ----- a decision the report keeps no equity for: none is shown, not 0% -----
const seen = async (view, el) => { await document.querySelectorAll('#rep-display button').find(b => b.dataset.display === view).click(); await wait(40); return `${words(el)} ${el.querySelectorAll('[data-tip]').map(e => e.dataset.tip).join(' ')}`; };
const all = async other => {
  const table = await seen('table', els.table), textures = await seen('textures', els.textures), overall = words(els.aggregate);
  await compare(other);
  return { table, textures, overall, both: words(els.compare) };
};
for (const [first, other] of [['A', 'B'], ['T', 'U']]) {
  await open(first);
  const there = await all(other);
  for (const [view, text] of Object.entries(there)) assert.match(text, view === 'both' ? /EQR 100%/ : /40\.0/, `${first}: ${view}`);
  await compare('');
  await els.ribbon.querySelectorAll('.hist-chip').find(c => /Check/.test(c.textContent)).click(); await wait(40);
  const none = await all(other);
  for (const [view, text] of Object.entries(none)) {
    assert.doesNotMatch(text, /(?<![\d.±])0(\.0+)?%?(?![\d.])|NaN/, `${first}: ${view}`);
    assert.match(text, /2\.00|33\.3%/, `${first}: ${view} has the EV`);
  }
  assert.match(none.overall, first === 'A' ? /BB equity — BB EQR —/ : /BB EV 2\.00 equity — · EQR —/);
  assert.match(none.table, /Equity: BB — · /);
  assert.doesNotMatch(none.both, /equity \d|EQR \d/, `${first} beside ${other}: no line for a number that is not there`);
  await compare('');
}

// A prize EV cannot be divided by the chip pot, even for an older report
// that supplied an EQR, or subtracted from the EV of a cash report.
for (const [name, cash] of [['C', 'B'], ['D', 'B'], ['P', 'U'], ['S', 'U']]) {
  await open(name);
  const prizes = await all(cash);
  assert.match(prizes.overall, players(name) === 3 ? /BTN EV 2\.00 equity 40\.0% · EQR —/ : /BB equity 40\.0% BB EQR —/, name);
  assert.match(prizes.table, /2\.00/);
  assert.doesNotMatch(prizes.both, /EQR \d+%|EV % pot|BB EV \d|NaN/, name);
  assert.match(prizes.both, /BB equity 40\.0%/);
  // a column per player with three, the first one's EV and EQR with two
  const gone = players(name) === 3 ? /— — —/g : /— —/g;
  assert.equal((prizes.both.match(gone) || []).length, BOARDS.length, `${name}: no chip EV or EQR deltas`);
  await compare('');
}
await open('W');
assert.match((await all('B')).both, /EQR 100%/, 'winner-take-all restores chip EQR');
await compare('');
// A report that divided by what winning is worth has its EQR, beside the one of a cash report too. Beside an older one
// of the same kind there is none to compare.
for (const [name, cash, old] of [['C99', 'B', 'C'], ['D99', 'B', 'D'], ['P99', 'U', 'P'], ['S99', 'U', 'S']]) {
  await open(name);
  const there = await all(cash);
  assert.match(there.overall, /EQR 100%/, name);
  assert.match(there.table, /EQR: BB 100%/, name);
  assert.match(there.both, /EQR 100% 100%/, name);
  assert.doesNotMatch(there.both, /EV % pot|BB EV \d|NaN/, name);
  await compare(old);
  assert.doesNotMatch(words(els.compare), /EQR \d+%/, `${name} beside ${old}`);
  await compare('');
}
await open('seven99');
assert.match((await all('B')).overall, /BB equity 40\.0% BB EQR —/);

// ----- three players: no equity has no EQR, a little has one, and the pool leaves the first out -----
await open('low');
const flops = [...(await seen('table', els.table)).matchAll(/Equity: BB (\S+)[\s\S]*?EQR: BB (\S+)/g)].map(m => `${m[1]} ${m[2]}`);
assert.deepEqual([...new Set(flops)].sort(), ['0.0% —', '1.0% 300%', '40.0% 100%']);
assert.match(words(els.aggregate), /BB EV 2\.00 equity 20\.3% · EQR 167%/);

// ----- what differs is named, the all-in settings too -----
await open('A');
for (const [name, says] of [['same', 'Same spot settings'], ['B', 'Differs: stack 97 vs 60'], ['jam', 'Differs: all-in threshold 67% vs 40%'],
  ['tiny', 'Differs: all-in threshold 67% vs 0.5%'], ['added', 'Differs: add all-in off vs on']]) {
  await compare(name);
  assert.equal(words(els.compare.querySelector('.rep-compare-diff')), says);
}
await open('T');
for (const [name, says] of [['sameT', 'Same spot settings'], ['U', 'Differs: stacks 97/97/97 vs 60/97/97'], ['P', 'Differs: tournament payouts or stacks'], ['own', 'Differs: CO sizes F 33,75/r60 vs 50']]) {
  await compare(name);
  assert.equal(words(els.compare.querySelector('.rep-compare-diff')), says);
}
await compare('');
// (sizes of their own are named by player)
await open('own');
assert.match(words(els.subtitle), /sizes BB F 33,75 \/ r60 .*CO F 50 · T .*BTN F 33,75/);

// ----- a report of another number of players ends the comparison -----
for (const [first, other, next, last] of [['A', 'B', 'T', 'U'], ['T', 'U', 'A', 'B']]) {
  await open(first);
  await compare(other);
  const both = words(els.compare);
  assert.match(both, /EV/, `${first} beside ${other}`);
  await open(next);
  assert.deepEqual(failed, []);
  assert.notEqual(words(els.compare), both, `${next} is open: nothing of ${first} and ${other} is left`);
  // and Compare works on, with a report of the same number of players
  await compare(last);
  assert.deepEqual(failed, []);
  assert.match(words(els.compare), /EV/, `${next} beside ${last}`);
  await compare('');
}

assert.deepEqual(failed, []);
assert.deepEqual(lost, []);
console.log('report compare: ok');
process.exit(0);
