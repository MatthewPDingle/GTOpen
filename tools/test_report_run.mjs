// The report queue (web/js/reports.js) on the page's own index.html against a
// small server made up here: a report that failed is not called done, and one
// that waits for a My Hands check says so.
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

const told = [], files = {};
let queued = null;   // the answer to RUN REPORT
let status = { running: false, name: '', done: 0, total: 25, queue: [] };
// the page looks at a running report two seconds after the last look: twenty times as soon here
const later = globalThis.setTimeout;
globalThis.setTimeout = (f, ms, ...more) => later(f, ms === 2000 ? 100 : ms, ...more);
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0];
  if (path === '/api/reports/get') { const file = files[JSON.parse(opt.body).name]; return file ? reply(200, file) : reply(400, { error: 'not there any more' }); }
  if (path === '/api/reports/queue') return reply(200, queued);
  if (path === '/api/reports/queue/remove') { status = { ...status, queue: status.queue.filter(q => q.id !== JSON.parse(opt.body).id) }; return reply(200, { ok: true }); }
  if (path === '/api/reports/status') return reply(200, status);
  if (path === '/api/reports') return reply(200, []);
  if (path === '/api/version') return reply(200, { version: '1', server_level: 99 });
  return reply(404, { error: 'none' });
};

const { initReports } = await import('../web/js/reports.js');
// the same boxes as app.js gives it
const app = web('js/app.js'), from = app.indexOf('initReports({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
const spot = { board: '7h2c2d', starting_pot: 10, effective_stack: 95, range_oop: 'AA', range_ip: 'KK', oop: [], ip: [], positions: ['BB', 'BTN'] };
initReports({ els, toast: text => told.push(text), onError: e => { told.push(e.message || e); }, currentSpot: () => ({ ...spot }), villains: () => null, openInBrowse() {}, openLine() {} });
await wait(30);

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
queued = { ok: true, queued: true, position: 1, id: 6, behind_hands: true };
status = { ...line('', ['six']), name: 'five', error: '' };
els.name.value = 'six';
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

assert.deepEqual(lost, []);
console.log('report run: ok');
process.exit(0);
