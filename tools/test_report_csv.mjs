// REPORTS "as CSV" (web/js/report_csv.js and the button in reports.js): the two tables, then the button on the
// page's own index.html against a small server made up here. A file has the numbers that are on the screen.
// node tools/test_report_csv.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { flopsCsv, classesCsv, csvName } from '../web/js/report_csv.js';
import { MADE_ORDER, DRAW_ORDER, EQA_LABELS } from '../web/js/classify.js';

/** A plain CSV reader, so the test does not trust the writer's own quoting: a list of lines by heading. */
function read(text) {
  const rows = [[]];
  let at = '', quoted = false;
  for (let i = text[0] === '\ufeff' ? 1 : 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) { if (c !== '"') at += c; else if (text[i + 1] === '"') { at += '"'; i++; } else quoted = false; }
    else if (c === '"') quoted = true;
    else if (c === ',') { rows.at(-1).push(at); at = ''; }
    else if (c === '\n') { rows.at(-1).push(at.replace(/\r$/, '')); at = ''; rows.push([]); }
    else at += c;
  }
  assert.deepEqual(rows.pop(), [], 'the file ends with a line break');
  const [head, ...lines] = rows;
  assert.equal(new Set(head).size, head.length, 'no two columns have the same name');
  for (const l of lines) assert.equal(l.length, head.length, 'every line has every column');
  return Object.assign(lines.map(l => Object.fromEntries(head.map((h, i) => [h, l[i]]))), { head });
}

// ----- the tables -----
const cats = (order, held) => order.map(key => held[key] || { w: 0, ev: 0, eq: 0, freqs: [0, 0, 0] });
const hands = held => ({ made: cats(MADE_ORDER, held), draw: cats(DRAW_ORDER, {}), eqa: cats(Object.keys(EQA_LABELS), {}) });
const strat = freqs => ({ actor: 0, actions: ['Check', 'Bet 3.3 (33%)', 'Bet 7.5 (75%)'], freqs });
const rows = [
  { label: 'All 2 flops', share: 1, pot: 10, exploit_pct: null, strat: strat([0.65, 0.25, 0.1]),
    players: [{ ev: 5.4, eq: 0.525, eqr: 1.01, w: 30, cats: null }, { ev: 4.6, eq: 0.475, eqr: 0.99, w: 30, cats: null }] },
  { board: 'AcKd4h', share: 2 / 3, pot: 10, exploit_pct: 0.31234, strat: strat([0.5, 0.3, 0.2]),
    players: [{ ev: 6.00004, eq: 0.55, eqr: 1.09, w: 20, hasEq: true, cats: hands({ set: { w: 1, ev: -0.5, eq: 0.9, freqs: [0, 0, 1] }, no_made: { w: 3, ev: 2, eq: 0.3, freqs: [1, 0, 0] } }) },
      { ev: 4, eq: 0.45, eqr: 0.89, w: 20, hasEq: true, cats: hands({ set: { w: 2, ev: 8, eq: 0.8 } }) }] },
  // the hand never gets to this point here: the report has zeros
  { board: '7c7d2h', share: 0, pot: 10, exploit_pct: 0.2, strat: strat([0, 0, 0]), players: [{ ev: 0, eq: 0, eqr: 0, w: 0, hasEq: false }, { ev: 0, eq: 0, eqr: 0, w: 0, hasEq: false }] },
];
const about = [['Report', 'SRP'], ['Line', 'BB Check, BTN Check']], told = { names: ['BB', 'BTN'], ev: 'EV', eqr: true, about };
let t = read(flopsCsv(rows, told));
assert.deepEqual(t.head, ['Flop', 'Weight %', 'Pot', 'BB equity %', 'BB EV', 'BB EQR %', 'BTN equity %', 'BTN EV', 'BTN EQR %',
  'BB Bet 7.5 (75%) freq %', 'BB Bet 3.3 (33%) freq %', 'BB Check freq %', 'Solved to % of pot', 'Report', 'Line']);
assert.deepEqual(Object.values(t[0]), ['All 2 flops', '100', '10', '52.5', '5.4', '101', '47.5', '4.6', '99', '10', '25', '65', '', 'SRP', 'BB Check, BTN Check']);
assert.deepEqual(Object.values(t[1]).slice(0, 13), ['Ac Kd 4h', '66.6667', '10', '55', '6', '109', '45', '4', '89', '20', '30', '50', '0.312']);
assert.deepEqual(Object.values(t[2]).slice(0, 13), ['7c 7d 2h', '0', '10', '', '', '', '', '', '', '', '', '', '0.2'], 'what is not there is empty, not a 0');
// an action that is never taken where others are is a 0
assert.equal(read(flopsCsv([{ ...rows[1], strat: strat([1, 0, 0]) }], told))[0]['BB Bet 7.5 (75%) freq %'], '0');
// no decision at this point, and no equity
t = read(flopsCsv([{ ...rows[1], strat: null, players: rows[1].players.map(p => ({ ...p, hasEq: false })) }], told));
assert.deepEqual([t[0]['BB equity %'], t[0]['BB EV'], t[0]['BB EQR %'], t.head.filter(h => /freq/.test(h)).length], ['', '6', '', 0]);
// an EV of 0 is a number, and so is the EV of the few hands whose weight the report rounds to 0
t = read(flopsCsv([{ ...rows[1], players: [{ ev: 0, eq: 0.3, eqr: 0, w: 20 }, { ev: 1.5, eq: 0.7, eqr: 1, w: 0 }] }], told));
assert.deepEqual([t[0]['BB EV'], t[0]['BB EQR %'], t[0]['BTN EV'], t[0]['BTN equity %']], ['0', '0', '1.5', '70']);
// EV that is not in chips says so and has no EQR; the numbers of another point say of which
t = read(flopsCsv(rows, { ...told, ev: 'ICM EV (bb)', eqr: false, when: ' at the first decision' }));
assert.deepEqual(t.head.slice(3, 7), ['BB equity % at the first decision', 'BB ICM EV (bb) at the first decision', 'BTN equity % at the first decision', 'BTN ICM EV (bb) at the first decision']);

const line = (flop, player, name) => t.find(l => l.Flop === flop && l.Player === player && l['Hand class'] === name);
t = read(classesCsv(rows, told));
assert.deepEqual(line('Ac Kd 4h', 'BB', 'Set'), { Flop: 'Ac Kd 4h', 'Weight %': '66.6667', Pot: '10', Player: 'BB', Grouping: 'Made hands', 'Hand class': 'Set', 'Share of range %': '25',
  EV: '-0.5', 'Equity %': '90', 'Bet 7.5 (75%) freq %': '100', 'Bet 3.3 (33%) freq %': '0', 'Check freq %': '0', Report: 'SRP', Line: 'BB Check, BTN Check' }, 'a loss is a number: it gets no apostrophe');
assert.equal(line('Ac Kd 4h', 'BTN', 'Set')['Check freq %'], '', 'the player who does not act has no actions');
assert.equal(line('Ac Kd 4h', 'BB', 'Quads'), undefined, 'a class nobody holds has no line');
assert.equal(read(classesCsv(rows, { ...told, ev: 'Side game EV (bb)' })).head[7], 'Side game EV (bb)');

// names are typed by people: a comma or a quote stays in its column, and a spreadsheet runs none of them as a formula
const text = flopsCsv(rows, { ...told, names: ['=1+1', '-SB'], about: [['Report', '@x, "y"'], ['Model', ' +2'], ['Line', '-SB Check'], ['Wide', '\uff1d1']] });
t = read(text);
assert.deepEqual([t.head[3], t.head[6], t.head[9]], ["'=1+1 equity %", "'-SB equity %", "'=1+1 Bet 7.5 (75%) freq %"]);
assert.deepEqual([t[0].Report, t[0].Model, t[0].Line, t[0].Wide], [`'@x, "y"`, "' +2", "'-SB Check", "'\uff1d1"]);
// Excel needs a mark in front for other letters, and only then
assert.deepEqual([flopsCsv(rows, told)[0], text[0], flopsCsv(rows, { ...told, about: [['Report', '\ubc84\ud2bc']] })[0]], ['F', '\ufeff', '\ufeff']);

assert.equal(csvName('BTN vs BB SRP', 'BB Check, BTN Bet 3.3 (33%)', 'flops'), 'BTN vs BB SRP - BB Check, BTN Bet 3.3 (33%) - flops.csv');
assert.equal(csvName('a/b:c?', '', 'flops'), 'a b c - flops.csv');
assert.equal(csvName('', '', 'hand classes'), 'report - hand classes.csv');
const long = [1, 2].map(k => csvName('x'.repeat(300), `${'BB Check, '.repeat(30)}BTN Bet ${k}`, 'flops'));
assert.ok(long.every(name => name.length < 200) && long[0] !== long[1], 'two long lines of a report are two names');

// 1,755 flops, every class held: well under a second of work
{
  const c = [0, 1].map(() => ({ ev: 1.23456, eq: 0.5, eqr: 1, w: 1, hasEq: true, cats: Object.fromEntries([['made', 17], ['draw', 8], ['eqa', 7]].map(([k, n]) => [k, Array.from({ length: n }, () => ({ w: 1, ev: 1.2345, eq: 0.4321, freqs: [0.2, 0.3, 0.5] }))])) }));
  const many = Array.from({ length: 1755 }, () => ({ board: 'AcKd4h', share: 1 / 1755, pot: 10, exploit_pct: 0.3, strat: strat([0.2, 0.3, 0.5]), players: c })), from = process.cpuUsage();
  assert.equal(classesCsv(many, told).split('\r\n').length, 1755 * 64 + 2);
  const { user } = process.cpuUsage(from);
  assert.ok(user < 3e6, `${user / 1e6} s`);
}

// ----- the button on the page -----
const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
El.prototype.insertAdjacentElement = function (where, e) { if (where === 'beforebegin') this.before(e); else this.after(e); return e; };
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const $ = id => document.getElementById(id);

const BOARDS = ['AhKd2c', '7s6s5h', 'QdQh3c', 'Jc8d4s'];
const size = { bet: '33,75', raise: '60' }, menu = [size, size, size];
const spot = { board: 'AhKd2c', starting_pot: 6, effective_stack: 97, rake_pct: 0, rake_cap: 0, max_raises: 3, range_oop: 'AA', range_ip: 'KK', oop: menu, ip: menu, positions: ['BB', 'BTN'] };
const villain = { player: 1, name: 'Data \u00b7 Nit \u00b7 trust 50%', trust: 0.5 };
const reports = {
  srp: { spot }, icm: { spot: { ...spot, icm: { payouts: [1, 1] } } }, prize: { spot: { ...spot, seven_deuce: { gain: 2, pay: 1 } } }, winner: { spot: { ...spot, icm: { payouts: [1] } } },
  model: { spot, villain }, running: { spot, complete: false }, fresh: { spot, complete: false, flops: [] }, twins: { spot: { ...spot, positions: ['BTN', 'BTN'] } },
  three: { kind: 'three', spot: { board: 'AhKd2c', starting_pot: 6, stacks: [97, 97, 97], ranges: ['AA', 'KK', 'QQ'], seats: ['BB', 'CO', 'BTN'], rake_pct: 0, rake_cap: 0, max_raises: 3, sizes: menu } }, 'old one': { spot, lines: false },
};
const root = { kind: 'action', actor: 0, street: 0, pot: 6, actions: ['Check', 'Bet 2 (33%)'], kinds: ['check', 'bet'] };
const reply1 = { ...root, actor: 1 }, over = { kind: 'terminal_fold', street: 0, pot: 6 }, card = { kind: 'chance', street: 1, pot: 6 };
const POINTS = { '': root, a0: reply1, a1: over, 'a0,a0': card, 'a0,a0,c': { ...root, street: 1 }, 'a0,a1': { ...root, pot: 8, actions: ['Fold', 'Call'], kinds: ['fold', 'call'] } };
/** Flop i at a point: more hands get there on some flops than on others, and to BTN's bet on 7s6s5h none. */
const at = (key, i) => {
  const point = POINTS[key], w = 100 + 37 * i + 20 * key.length;
  if (point === over) return { ...point, players: [] };
  if (key === 'a0,a1' && i === 1) return { ...point, freqs: [0, 0], players: [0, 1].map(() => ({ w: 0, ev: 0, eq: 0, eqr: 0, cats: hands({}) })) };
  const acts = (p, freqs) => (p === point.actor ? { freqs } : {});
  const held = p => hands({ set: { w: w / 4, ev: 5 + i + p, eq: 0.9, ...acts(p, [0.1 * i, 1 - 0.1 * i]) }, no_made: { w: 3 * w / 4, ev: 1 + p, eq: 0.2 + i / 50, ...acts(p, [0.9, 0.1]) } });
  const players = [0, 1].map(p => ({ w, ev: 2 + i / 3 + p, ...(point.kind === 'action' ? { eq: 0.4 + i / 30 + p / 9, eqr: 0.9 + i / 20, cats: held(p) } : {}) }));
  return { ...point, ...(point.actions ? { freqs: [0.6 - i / 10, 0.4 + i / 10] } : {}), players };
};
/** With three players: one of them more, and after BB's check BB has folded. */
const atThree = (key, i) => {
  const line = at(key, i), third = { ...line.players[1], cats: at(key, i).players[1].cats, ev: 1 + i };
  return { ...line, players: [key ? { w: 0, ev: 0, out: true } : line.players[0], line.players[1], third] };
};
let slow = null;   // { name, until }: this report's lines take their time
const routes = {
  '/api/version': () => ({ version: '1', server_level: 99 }),
  '/api/reports': () => Object.keys(reports).map(name => ({ name, created: 1766000000, lines: reports[name].lines ?? true, complete: true, n_flops: 4, summary: name === 'srp' ? { title: 'best size', size: 33 } : { title: name } })),
  '/api/reports/get': b => ({ name: b.name, created: 1766000000, lines: true, complete: true, target_pct: 0.35,
    flops: BOARDS.map((board, i) => ({ board, weight: 1, exploit_pct: 0.3, players: [0, 1].map(p => ({ ev: 2 + i + p, eq: 0.4 + i / 30, eqr: 1 })), root: { ...root, freqs: [0.6, 0.4] }, vs_check: { ...reply1, freqs: [0.7 - i / 10, 0.3 + i / 10] } })), ...reports[b.name] }),
  '/api/reports/lines': async b => {
    if (slow?.name === b.name) await slow.until;
    const steps = b.line ? b.line.split(',') : [];
    return { history: [...steps, ''].map((_, d) => ({ freqs: [0.6, 0.4], ...POINTS[steps.slice(0, d).join(',')], ev: [2, 2], n_flops: 4 })),
      rows: BOARDS.map((board, i) => ({ board, weight: 1 + i, exploit_pct: 0.3, s: (b.name === 'three' ? atThree : at)(b.line, i) })) };
  },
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

const button = $('rep-csv'), offered = () => (button.classList.contains('hidden') ? null : button.textContent);
let file = null;
URL.createObjectURL = blob => { file = { blob }; return 'blob:x'; };
URL.revokeObjectURL = () => {};
const make = document.createElement;
document.createElement = tag => { const e = make.call(document, tag); if (tag === 'a') e.click = async () => { file.name = e.download; }; return e; };
const save = async () => { file = null; assert.ok(offered()); await button.click(); return read(await file.blob.text()); };
const open = async name => { await els.library.querySelectorAll('.report-item').find(r => r.dataset.name === name).click(); await wait(40); };
const view = async key => { await document.querySelectorAll('#rep-display button').find(b => b.dataset.display === key).click(); await wait(20); };
const act = async word => { await els.ribbon.querySelectorAll('.hist-seg').at(-1).querySelectorAll('.hist-chip').find(c => c.textContent.includes(word)).click(); await wait(40); };
const filter = async key => { await els.controls.querySelectorAll('#rep-tex button').find(b => b.dataset.t === key).click(); await wait(20); };
/** The page rounds more than the file does: `off` is half of its last digit. */
const near = (a, b, off, what) => assert.ok(Math.abs(a - b) <= 1.12 * off, `${what}: ${a} and ${b}`);

/** The first line of the file is what the page says over the chart, and the average of the other lines by their weights. */
const same = (t, who) => {
  const said = words(els.aggregate), [all, ...flops] = t, one = re => +(said.match(re) || [])[1];
  near(all['BB EV'], one(/BB EV ([\d.]+)/), 0.005, 'BB EV');
  near(all['BTN EV'], one(/BTN EV ([\d.]+)/), 0.005, 'BTN EV');
  near(all['BB equity %'], one(/BB equity ([\d.]+)%/), 0.05, 'equity');
  near(all['BB EQR %'], one(/BB EQR ([\d.]+)%/), 0.5, 'EQR');
  const [, action, often] = said.match(/(Check|Call) ([\d.]+)%/);
  near(all[`${who} ${action} freq %`], often, 0.05, action);
  near(flops.reduce((s, l) => s + +l['Weight %'], 0), 100, 0.001, 'weights');
  for (const h of t.head.filter(h => /EV|equity|EQR|freq/.test(h))) near(flops.reduce((s, l) => s + l['Weight %'] * l[h] / 100, 0), all[h], 0.006, h);
  assert.equal(said.match(/(\d+) \/ 4 flops/)[1], String(flops.length));
};
assert.equal(offered(), null, 'no report is open');
await open('srp');
let csv = await save();
same(csv, 'BB');
assert.equal(csv[0].Flop, 'All 4 flops');
assert.deepEqual([csv[0].Report, csv[0].Line, csv[0].Model], ['srp', 'start of the flop', 'GTO']);
assert.equal(file.name, 'best size \u00b7 33% - flops.csv', 'the title on the page, and the size that tells the reports of a size comparison apart');
// the flops of the table, in its order
await view('table');
const order = () => els.table.querySelectorAll('.combo-row:not(.head) .rep-board').map(e => e.textContent.replace(/[^\dA-Z]/g, ''));
csv = await save();
assert.deepEqual(csv.slice(1).map(l => l.Flop.replace(/[^\dA-Z]/g, '')), order());
els.controls.querySelector('#rep-sort').value = 'ev0';
await els.controls.querySelector('#rep-sort').fire('change'); await wait(20);
csv = await save();
assert.deepEqual([csv.slice(1).map(l => l.Flop.replace(/[^\dA-Z]/g, '')), csv[1].Flop], [order(), 'Jc 8d 4s']);

// at another point of the hand, with a filter
await act('Check');
csv = await save();
same(csv, 'BTN');
assert.deepEqual([csv[0].Line, file.name], ['BB Check', 'best size \u00b7 33% - BB Check - flops.csv']);
await filter('rainbow');
csv = await save();
same(csv, 'BTN');
assert.deepEqual([csv[0].Flop, csv.length, file.name], ['3 of 4 flops: rainbow', 4, 'best size \u00b7 33% - BB Check - rainbow flops.csv']);
await filter('acehigh');
assert.equal((await save())[0].Flop, '1 of 4 flops: A-high');
await filter('mono');
assert.equal(offered(), null, 'no flop, no file');
await filter('all');

// the hand classes: the first lines are those of the view, for both players
await view('hands');
assert.equal(offered(), 'HAND CLASSES AS CSV');
csv = await save();
for (const [p, name] of [[0, 'BB'], [1, 'BTN']]) {
  await els.cats.querySelectorAll('[data-p]').find(b => b.dataset.p === String(p)).click(); await wait(20);
  const seen = els.cats.querySelectorAll('.combo-row:not(.head)');
  assert.equal(seen.length, 2);
  for (const row of seen) {
    const tip = row.dataset.tip, l = csv.find(l => l.Flop === 'All 4 flops' && l.Player === name && tip.startsWith(l['Hand class']));
    near(l['Share of range %'], tip.match(/share: ([\d.]+)%/)[1], 0.05, 'share');
    near(l.EV, tip.match(/EV: ([\d.]+)/)[1], 0.005, 'EV');
    near(l['Equity %'], tip.match(/Equity: ([\d.]+)%/)[1], 0.05, 'equity');
    if (p === 1) near(l['Check freq %'], tip.match(/Check ([\d.]+)%/)[1], 0.05, 'check'); else assert.equal(l['Check freq %'], '');
    // by weight and share the flops' lines give it again
    const flops = csv.filter(x => x.Flop !== 'All 4 flops' && x.Player === name && x['Hand class'] === l['Hand class']), w = x => x['Weight %'] * x['Share of range %'];
    near(flops.reduce((s, x) => s + w(x) * x.EV, 0) / flops.reduce((s, x) => s + w(x), 0), l.EV, 0.006, 'EV by weight');
  }
}
await filter('rainbow'); await save();
assert.equal(file.name, 'best size \u00b7 33% - BB Check - hand classes on rainbow flops.csv');
await filter('all');

// a flop on which no hand gets here counts for nothing, and has no numbers. Alone it leaves none at all
await act('Bet 2');
await view('chart');
csv = await save();
same(csv, 'BB');
const never = csv.find(l => l.Flop === '7s 6s 5h');
assert.deepEqual([csv[0].Pot, never['Weight %'], never['BB EV'], never['BB Call freq %']], ['8', '0', '', '']);
await filter('twotone');
csv = await save();
assert.deepEqual(csv.map(l => [l.Flop, l['Weight %'], l['BB EV'], l['BTN equity %'], l['BB Call freq %']]), [['1 of 4 flops: two-tone', '100', '', '', ''], ['7s 6s 5h', '', '', '', '']]);
await filter('all');
await els.ribbon.querySelectorAll('.hist-head')[1].click(); await wait(40);
await view('hands');

// going to the turn: both players' EV, no decision and no classes. The next street has a decision again
assert.ok(/ actions\./.test(button.dataset.tip));
await act('Check');
assert.equal(offered(), 'FLOPS AS CSV');
assert.ok(!/action/.test(button.dataset.tip), 'the tip claims no more than there is');
csv = await save();
assert.deepEqual([csv[0].Line, csv[0]['BB equity %'], csv.head.some(h => /freq/.test(h))], ['BB Check, BTN Check', '', false]);
near(csv[0]['BB EV'], words(els.aggregate).match(/BB EV ([\d.]+)/)[1], 0.005, 'EV');
await act('any turn');
assert.equal((await save())[0].Line, 'BB Check, BTN Check, any turn');

// not in Compare, which shows two reports, and not where the hand is over
await view('compare');
assert.equal(offered(), null);
await view('chart');
assert.equal(offered(), 'FLOPS AS CSV');
assert.ok(/ action /.test(button.dataset.tip));
await els.ribbon.querySelectorAll('.hist-head')[0].click(); await wait(40);
await act('Bet 2');
assert.equal(offered(), null, 'the hand is over: the report has no numbers there');
await els.ribbon.querySelectorAll('.hist-head')[0].click(); await wait(40);
// a click while something else is on its way saves what is on the screen: another report, or the next point with a
// second report to compare (the page waits for both)
for (const [name, start, said] of [['icm', () => act('Check'), ['srp', 'BB Check']], ['model', () => open('model'), ['model', 'start of the flop']]]) {
  if (name === 'icm') {
    await view('compare');
    els.compare.querySelector('#rep-compare-select').value = name;
    await els.compare.querySelector('#rep-compare-select').fire('change'); await wait(40);
    await view('chart');
  }
  let go;
  slow = { name, until: new Promise(r => { go = r; }) };
  const moving = start();
  await wait(20);
  csv = await save();
  same(csv, 'BB');
  assert.deepEqual([csv[0].Report, csv[0].Line, csv[0].Model, file.name], ['srp', 'start of the flop', 'GTO', 'best size \u00b7 33% - flops.csv']);
  go(); slow = null; await moving;
  csv = await save();
  assert.deepEqual([csv[0].Report, csv[0].Line], said);
  await els.ribbon.querySelectorAll('.hist-head')[0].click(); await wait(40);
}

// prizes: the EV is not in chips, and there is no EQR
for (const [name, ev, eqr] of [['icm', 'BB ICM EV (ICM bb equivalents)', false], ['prize', 'BB Side game EV (bb including the side game)', false], ['winner', 'BB EV', true]]) {
  await open(name);
  csv = await save();
  assert.deepEqual([csv.head.includes(ev), csv.head.some(h => /EQR/.test(h)), csv.head.filter(h => /EV/.test(h)).length], [true, eqr, 2], name);
  await view('hands');
  assert.ok((await save()).head.includes(ev.slice(3)), name);
  await view('chart');
}
await open('model');
assert.equal((await save())[0].Model, 'BTN: Nit \u00b7 trust 50%');
// three players: a column each, and one who has folded has no numbers and does not weigh the flops
await open('three');
assert.match(button.dataset.tip, /all three players/);
csv = await save();
assert.deepEqual(csv.head.filter(h => / EV$/.test(h)), ['BB EV', 'CO EV', 'BTN EV']);
const ace = () => csv.find(l => l.Flop === 'Ah Kd 2c');
assert.deepEqual(['BB', 'CO', 'BTN'].map(n => ace()[`${n} EV`]), ['2', '3', '1']);
await act('Check');
csv = await save();
assert.deepEqual([csv[0]['BB EV'], ace()['BB EV'], ace()['CO EV'], ace()['BTN EV']], ['', '', '3', '1']);
near(csv.slice(1).reduce((s, l) => s + +l['Weight %'], 0), 100, 0.001, 'weights');
await view('hands');
csv = await save();
assert.deepEqual([...new Set(csv.map(l => l.Player))].sort(), ['BTN', 'CO']);
await view('chart');
await open('running');
assert.equal((await save())[0].Flop, 'All 4 flops so far');
await open('fresh');
assert.equal(offered(), null, 'a report without a finished flop');
await open('twins');
await act('Check');
csv = await save();
assert.deepEqual([csv.head.includes('IP EV'), csv[0].Line], [true, 'OOP Check'], 'two seats of one name are OOP and IP');

// a report from before the line summaries: its EV and equity are those of the first decision
await open('old one');
csv = await save();
assert.deepEqual([csv[0].Line, csv[0].Pot, csv[1]['Weight %'], csv[1]['BB Check freq %']], ['start of the flop', '6', '25', '60']);
near(csv[0]['BB EV'], words(els.aggregate).match(/BB EV ([\d.]+)/)[1], 0.005, 'EV');
await els.controls.querySelectorAll('#rep-node button').find(b => b.dataset.n === 'vs_check').click(); await wait(20);
csv = await save();
assert.deepEqual([csv[0].Line, file.name], ['BB Check', 'old one - BB Check - flops.csv']);
near(csv[0]['BTN Check freq %'], words(els.aggregate).match(/Check ([\d.]+)%/)[1], 0.05, 'check');
near(csv[0]['BB EV at the first decision'], words(els.aggregate).match(/BB EV ([\d.]+)/)[1], 0.005, 'EV');

assert.deepEqual([failed, lost], [[], []]);
console.log('report csv: ok');
process.exit(0);
