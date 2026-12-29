// Browse's "Find best size" box (web/js/best_size.js) against a small server
// made up here: it follows its own run and no other, and shows an answer only
// where it was asked for.
// node tools/test_best_size_box.mjs
import assert from 'node:assert/strict';
import { El, reply, until, wait, words } from './mini_dom.mjs';

// the box looks at its run every two seconds: a hundred times as often here
const every = globalThis.setInterval;
globalThis.setInterval = (f, ms) => every(f, ms / 100);

let status = { running: false, name: '' };
const files = {}, stopped = [], told = [], asked = [];
const routes = {
  '/api/reports/run': b => { asked.push(b.sweep.sizes); status = { running: true, name: b.name, step: 'size 33% (1/2)' }; return { ok: true, solves_per_board: 2 }; },
  '/api/reports/status': () => status,
  '/api/reports/get': b => files[b.name],
  '/api/reports/stop': b => { stopped.push(b.name); return { ok: true }; },
};
globalThis.fetch = async (url, opt = {}) => {
  const got = routes[String(url)]?.(opt.body ? JSON.parse(opt.body) : {});
  return got ? reply(200, got) : reply(400, { error: 'not there any more' });
};

const { initBrowseBestSize, initBestSizeView, typedSizes } = await import('../web/js/best_size.js');
const el = document.body.appendChild(new El('div'));
let spot = { board: 'AhKs2d', starting_pot: 20, effective_stack: 60, oop: [], ip: [], positions: ['BB', 'BTN'] };
const box = initBrowseBestSize(el, { toast: text => told.push(text), currentSpot: () => JSON.parse(JSON.stringify(spot)), tree: () => `pot ${spot.starting_pot}`, posLabel: p => ['BB', 'BTN'][p], openInBrowse() {}, refreshReports() {}, openReport() {} });
const at = (path = []) => box.update({ node_type: 'action', player: path.length, board: ['Ah', 'Ks', '2d'], actions: [{ kind: 'check' }, { kind: 'bet' }] }, path);
const check = { type: 'action', index: 0 };
const shown = () => words(el);
const find = async sizes => { el.querySelector('#bsb-sizes').value = sizes; await el.querySelector('#bsb-run').click(); await until('it runs', () => /STOP/.test(shown())); };
const saved = (name, best, more = {}) => {
  files[name] = { name, complete: true, spot, sweep: { player: 0, sizes: [33, 75] }, flops: [{ board: 'AhKs2d', points: [33, 75].map(size => ({ size, ev_pct: size === best ? 52 : 47, exploit_pct: 0.1 })), verdict: { best, best_ev_pct: 52, best_grid: best, band: [best, best], ties: [best] } }], ...more };
};
const NAME = 'Find best size AhKs2d BB';

// ----- what is typed is what is solved: a size of SETUP that is no percentage is not left out in silence -----
assert.deepEqual(typedSizes('75, 33%; 33 12.5'), { sizes: [12.5, 33, 75] });
assert.deepEqual(typedSizes(' , '), { sizes: [] });
at();
for (const [text, word] of [['33 e 75', 'e'], ['2e150', '2e150'], ['33,all-in', 'all-in'], ['50;2.5x', '2.5x']]) {
  el.querySelector('#bsb-sizes').value = text;
  await el.querySelector('#bsb-run').click();
  await wait(5);
  assert.match(told.splice(0).join(), new RegExp(`^“${word}” is not a percentage`));
}
assert.deepEqual(asked, [], 'and nothing is solved');

// ----- a report waits behind it: the box ends with its own run -----
at();
await find('75 33%');
assert.deepEqual(asked, [[33, 75]]);
await until('the first solve', () => /size 33% \(1\/2\)/.test(shown()));
saved(NAME, 33);
status = { running: true, name: 'a long one', step: '', done: 0, total: 95 };
await until('its own answer', () => /Best 33%/.test(shown()));
assert.doesNotMatch(shown(), /STOP|starting/);

// The wire scales EV to the solve target. Only chip EV is a pot share.
// The box, saved report, detail row and curve all use the report's units.
assert.match(shown(), /52\.00%/);
const viewer = new El('div');
const report = initBestSizeView(viewer, {});
for (const [extra, expected] of [
  [{ icm: { payouts: [1, 0, 0] } }, /52\.00%/],
  [{ icm: { payouts: [50, 50] } }, /ICM bb equivalents/],
  [{ side_gains: [[3, -3], [-3, 3]] }, /bb including the side game/],
  [{ seven_deuce: { gain: 15, pay: 5 } }, /bb including the side game/],
]) {
  const special = { ...spot, ...extra };
  await find('33 75');
  saved(NAME, 33, { spot: special });
  status = { running: false, name: NAME };
  await until('priced answer', () => /Best 33%/.test(shown()));
  assert.match(shown(), expected);
  report.render(files[NAME]);
  assert.match(words(viewer), expected);
  if (!extra.icm || extra.icm.payouts[1] > 0) {
    for (const html of [shown(), words(viewer)]) {
      assert.match(html, /10\.40 bb/);
      assert.doesNotMatch(html, /52\.00%|EV % pot|NaN/);
    }
    await viewer.querySelector('.bs-open').click();
    assert.match(words(viewer), /10\.400 bb/);
    assert.match(words(viewer), /−1\.000 bb/);
    assert.match(words(viewer), /0\.100%/, 'exploitability keeps its own unit');
    await viewer.querySelector('.bs-open').click();
  }
}

// STOP is for its own run, whatever has begun since
await find('33 75');
status = { running: true, name: 'a long one', step: '' };
await el.querySelector('#bsb-stop').click();
assert.deepEqual(stopped, [NAME]);
await until('the end', () => !/STOP/.test(shown()));

// a run that failed says why, also when the next one is running by then; the
// next one's own fault is not told here
await find('33 75');
files[NAME] = { name: NAME, complete: false, error: 'AhKs2d: tree too large', flops: [] };
status = { running: true, name: 'a long one', step: '' };
await until('the reason', () => /AhKs2d: tree too large/.test(shown()));
await find('33 75');
saved(NAME, 75);
status = { running: false, name: 'a long one', error: 'QcJd3c: no room on the disk' };
await until('its own answer again', () => /Best 75%/.test(shown()));
assert.doesNotMatch(shown(), /no room/);

// ----- the answer stands at the decision it was asked for, and only there -----
await find('33 75');
at([check]);   // the button's bet after a check, with the big blind's sizes still solving
saved(NAME, 33);
status = { running: false, name: NAME, error: '' };
await until('the end again', () => /FIND/.test(shown()));
assert.match(shown(), /BTN's bet here/);
assert.doesNotMatch(shown(), /Best \d/, 'the big blind\'s answer is not the button\'s');
assert.deepEqual(told.splice(0), [`${NAME}: done`]);
at();
assert.match(shown(), /BB's bet here.*Best 33%/, 'it is there again on the way back');
spot = { ...spot, starting_pot: 60 };
at();
assert.doesNotMatch(shown(), /Best \d/, 'nor is it the answer for another pot on the same board');
// what went wrong is told where it did
routes['/api/reports/run'] = () => null;
await el.querySelector('#bsb-run').click();
await until('the refusal', () => /not there any more/.test(shown()));
at([check]);
assert.doesNotMatch(shown(), /not there any more/);

await wait(40);
assert.deepEqual(told, []);
console.log('best size box: ok');
process.exit(0);
