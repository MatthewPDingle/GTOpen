// RUN REPORT (web/js/reports.js) on the page's own index.html against a small
// server made up here: a double click is one report, not a second one under a
// name nobody gave it, a report that failed is not called done, and one that
// waits for a My Hands check says so. A report that does not fit on the
// graphics card says so on the form and asks before it runs, and so does one
// that is written over another: a size run goes with the reports of its sizes.
// node tools/test_report_run.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';

const lost = [];   // rejections nobody caught
process.on('unhandledRejection', e => lost.push(e));
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');

// what this page needs beyond the small one
El.prototype.insertAdjacentElement = function (where, e) { if (where === 'beforebegin') this.before(e); else this.after(e); return e; };

const queued = [], told = [], files = {}, cardAsked = [];
let refuse = false, status = null;
let answer = null;   // what RUN REPORT is told, where the line alone does not say it
/** In the library: a report, and a size run with the reports of its sizes. */
const library = [
  { name: 'pairs', flops: 25, created: 1, spot: {} },
  { name: 'sizes', kind: 'sweep', flops: 25, created: 2, spot: {} },
  ...[33, 75].map(x => ({ name: `sizes - ${x}`, sweep_parent: 'sizes', flops: 25, created: 2, spot: {} })),
];
let card = null, time = null;   // what the server says of the card and of the time; none: an older server
// the page looks at a running report two seconds after the last look, and waits ten for the card: sooner here
const later = globalThis.setTimeout, sooner = { 2000: 100, 10000: 600 };
globalThis.setTimeout = (f, ms, ...more) => later(f, sooner[ms] ?? ms, ...more);
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0];
  if (path === '/api/reports/get') { const file = files[JSON.parse(opt.body).name]; return file ? reply(200, file) : reply(400, { error: 'not there any more' }); }
  if (path === '/api/reports/queue') {
    const { name } = JSON.parse(opt.body);
    if (refuse) return reply(400, { error: 'not now' });
    queued.push(name);
    return reply(200, answer || { ok: true, queued: queued.length > 1, position: queued.length - 1 });
  }
  if (path === '/api/reports/queue/remove') { status = { ...status, queue: status.queue.filter(q => q.id !== JSON.parse(opt.body).id) }; return reply(200, { ok: true }); }
  if (path === '/api/reports/status') return reply(200, status || { running: queued.length > 0, name: queued[0], done: 0, total: 25, queue: [] });
  if (path === '/api/reports') return reply(200, library);
  if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
  if (path === '/api/reports/card' && card) { cardAsked.push(JSON.parse(opt.body)); return reply(200, await card()); }
  if (path === '/api/reports/estimate' && time) return reply(200, time);
  return reply(404, { error: 'none' });
};
globalThis.confirm = () => true;

const { initReports } = await import('../web/js/reports.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initReports({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
const spot = { board: '7h2c2d', starting_pot: 10, effective_stack: 95, range_oop: 'AA', range_ip: 'KK', oop: [], ip: [], positions: ['BB', 'BTN'] };
const failed = [];
initReports({ els, toast: text => told.push(text), onError: (e, retry) => { failed.push(retry); told.push(e.message || e); }, currentSpot: () => ({ ...spot }), villains: () => null, openInBrowse() {}, openLine() {} });
await wait(30);

// ----- the best bet size: "e" is a size of SETUP, not one to compare -----
const sweep = document.getElementById('rep-sweep'), sizes = document.getElementById('rep-sweep-sizes');
sweep.checked = true;
sizes.value = '33 e';
els.run.click();
await wait(60);
assert.match(told.splice(0).join(), /^find the best bet size: “e” is not a percentage/);
assert.deepEqual(queued, []);
sweep.checked = false;

// ----- two clicks, the second after the server has answered the first -----
els.name.value = 'my report';
els.run.click();
await wait(120);
assert.equal(els.name.value, '');
els.run.click();
await wait(120);
assert.deepEqual(queued, ['my report']);

// ----- the next report has other flops: it goes in at once -----
els.flops.value = els.flops.options.map(o => o.value).find(v => v !== els.flops.value);
els.name.value = 'the next one';
els.run.click();
await wait(60);
assert.deepEqual(queued, ['my report', 'the next one']);

// ----- without a name it gets the time on the user's clock -----
process.env.TZ = 'Asia/Seoul';   // half past six in the evening in London is the next day there
const real = Date.now;
Date.now = () => Date.UTC(2026, 11, 25, 18, 36);
globalThis.Date = class extends Date { constructor(...a) { super(...(a.length ? a : [Date.now()])); } };
els.flops.value = els.flops.options.map(o => o.value)[2];
els.run.click();
await wait(60);
assert.equal(queued.pop(), 'report 2026-12-26 0336');
Date.now = real;

// ----- a run that failed can be pressed again at once -----
els.name.value = 'a third';
els.flops.value = els.flops.options.map(o => o.value).findLast(v => v !== els.flops.value);
refuse = true;
els.run.click();
await wait(60);
assert.equal(failed.length, 1);
refuse = false;
failed[0]();
await wait(60);
assert.deepEqual(queued, ['my report', 'the next one', 'a third']);

// ----- the queue goes on behind a report that failed: it is not called done, and says why -----
const line = (name, waiting = []) => ({ running: !!name, name, done: 1, total: 25, seconds: 1, board: 'AhKs2d', queue: waiting.map((name, id) => ({ id, name, flops: 25, kind: 'report' })) });
const file = (name, more = {}) => { files[name] = { name, created: 1, spot, target_pct: 0.35, complete: true, lines: true, flops: [], ...more }; };
status = line('one', ['two', 'three', 'four', 'five']);
file('one'); file('two', { complete: false, error: 'AdAc9c: tree too large' }); file('three', { complete: false }); file('four', { complete: false, error: 'no room on the disk' }); file('five');
await wait(250);
told.length = 0;
const toastEl = document.getElementById('toast'), says = () => { const text = words(toastEl); toastEl.textContent = ''; return [...told.splice(0), text].filter(Boolean); };
status = line('two', ['three', 'four', 'five']);
await until('the end of "one"', () => told.length > 0);
assert.deepEqual(says(), ['report "one" done']);
await wait(60);   // it opens, as nothing else was open
status = line('three', ['four', 'five']);
await until('the end of "two"', () => told.length > 0);
assert.deepEqual(says(), ['“two” failed: AdAc9c: tree too large']);
// "three" was stopped, and "four" came and went before the page looked again
status = line('five');
await until('the end of "four"', () => told.length > 0);
await wait(60);
assert.deepEqual(says(), ['“four” failed: no room on the disk', '“three” stopped OPEN']);
status = { ...line(''), name: 'five', error: '' };
await wait(300);
assert.deepEqual(says(), ['“five” done OPEN']);

// ----- RUN REPORT during a My Hands check: the report waits, and the one before it did not end now -----
answer = { ok: true, queued: true, position: 1, id: 6, behind_hands: true };
status = { ...line('', ['six']), name: 'five', error: '' };
const otherFlops = () => { els.flops.value = els.flops.options.map(o => o.value).find(v => v !== els.flops.value); };   // (no double click)
els.name.value = 'six';
otherFlops();
els.run.click();
await wait(300);
assert.deepEqual(says(), ['report "six" added to the queue, place 1; it starts when the My Hands check ends']);
assert.equal(els.run.textContent, 'RUN REPORT');
assert.match(words(document.getElementById('rep-queue')), /Waiting 1 · six · 25 flops/);
// taken out of the queue during the check: that ends no report either
document.querySelector('#rep-queue .report-delete').click();
await wait(300);
assert.deepEqual(says(), []);
assert.equal(words(document.getElementById('rep-queue')), '');
// the check ended: the report runs, and its end is told
els.name.value = 'six';
otherFlops();
els.run.click();
await wait(60);
says();
status = line('six');
file('six');
await wait(250);
assert.match(els.progress.textContent, /six: 1\/25/);
status = { ...line(''), name: 'six', error: '' };
await wait(300);
assert.deepEqual(says(), ['“six” done OPEN']);

// ----- not all of it fits on the graphics card: the form says so -----
const line1 = document.getElementById('rep-estimate'), line2 = document.getElementById('rep-card-warn');
const shows = () => [line1, line2].map(el => (el.classList.contains('hidden') ? '' : words(el)));
const form = document.querySelector('details.rep-create');
const change = async () => { form.fire('change'); await wait(320); };
card = async () => ({ short: null });
await change();
assert.equal(cardAsked.length, 0);   // the form is closed
form.open = true;
await change();
assert.equal(cardAsked.length, 1);
const short = { flops: 47, over: 12, after: 0, step: 'why', need_gb: 6.1, room_gb: 5, room: 'others' };
const lines = async (basis, room) => {
  time = { flops: 47, estimate: { seconds: 1500, basis, from: 'x' } };
  card = async () => ({ short: room && { ...short, room } });
  await change();
  return shows();
};
assert.deepEqual(await lines('other', null), ['Takes roughly 25 min', '']);
assert.match((await lines('same', 'others'))[1], /^12 of the 47 flops do not fit in what is free on your graphics card now/);
// a time stands beside it only where the report it is from met the same: this spot, on a card that never holds it
assert.deepEqual([(await lines('other', 'most'))[0], (await lines('same', 'others'))[0], (await lines('same', 'most'))[0]], ['', '', 'Takes about 25 min']);

// the answer for the form as it was comes late: it is not what the form says now
card = async () => { await wait(500); return { short }; };
await change();
card = async () => ({ short: null });
await change();
await wait(400);
assert.equal(shows()[1], '');

// ----- and RUN REPORT asks, with what is free by then -----
const asked = [];
let yes = false;
globalThis.confirm = text => { asked.push(text); return yes; };
const press = async name => { els.name.value = name; queued.length = 0; asked.length = 0; cardAsked.length = 0; els.run.click(); await wait(60); return [asked.length, ...queued]; };
card = async () => ({ short });
status = { ...line(''), name: 'six', error: '' };
assert.deepEqual(await press('seven'), [1]);
assert.match(asked[0], /^12 of the 47 flops do not fit .*\n\n.* 5 GB is free\..*\n\nRun the report anyway\?$/);
assert.equal(cardAsked[0].flops, +els.flops.value);
assert.match(shows()[1], /^12 of the 47/);
assert.equal(els.name.value, 'seven');
assert.deepEqual(await press('seven'), [1]);   // No is not the first half of a double click
yes = true;
assert.deepEqual(await press('seven'), [1, 'seven']);
otherFlops();
status = line('seven');
await wait(250);
await press('eight');
assert.match(asked[0], /Add it to the queue anyway\?$/);
card = async () => ({ short: null });
otherFlops();
assert.deepEqual(await press('nine'), [0, 'nine']);

// ----- a slow answer: a second click meanwhile is a double click, and in the end it runs without -----
card = async () => { await wait(100); return { short }; };
otherFlops();
els.name.value = 'ten';
queued.length = 0; asked.length = 0;
els.run.click();
await wait(30);
els.run.click();
await wait(200);
assert.deepEqual([asked.length, ...queued], [1, 'ten']);
card = () => new Promise(() => {});
otherFlops();
await press('eleven');
await wait(350);
assert.deepEqual([shows()[1], ...queued], ['Checking the graphics card…']);
await wait(400);
assert.deepEqual([shows()[1], asked.length, ...queued], ['', 0, 'eleven']);
// an older server knows nothing of the card
card = null;
otherFlops();
assert.deepEqual(await press('twelve'), [0, 'twelve']);

// ----- a name that is taken: what goes with it is said before it goes -----
yes = false;
otherFlops();
assert.deepEqual(await press('Pairs'), [1]);
assert.match(asked[0], /^"pairs" already exists — overwrite it\?$/);
assert.deepEqual(await press('Sizes'), [1]);
assert.match(asked[0], /^"sizes" already exists, with 2 size reports\. Overwrite all of them\?$/);
yes = true;
assert.deepEqual(await press('sizes'), [1, 'sizes']);

assert.deepEqual(lost, []);
console.log('report run: ok');
process.exit(0);
