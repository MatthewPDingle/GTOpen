// Run the actual markup, event handlers, HTTP client and polling in a small DOM.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait } from './mini_dom.mjs';
import { Subgame, LOOK_LEVEL, OFF_TIP } from '../web/js/subgame.js';

const page = new El();
page.innerHTML = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
const host = page.querySelector('#subgame-browse');
const changes = [], calls = [];
const panel = new Subgame(host, changed => changes.push(changed));
const visible = el => !el.classList.contains('hidden');
const action = { node_type: 'action', players: [{}, {}], pot: 20 };
const chance = { ...action, node_type: 'chance' };
const spot = { starting_pot: 10, effective_stack: 30 };
const line = [{ type: 'action', index: 0 }, { type: 'action', index: 0 }];
const turn = [...line, { type: 'card', card: '9h' }];
const label = 'Check · Check · 9h <img src=x onerror=alert(1)>';
const live = {
  state: 'running', path: turn, label, iteration: 13, max_iterations: 500, engine: 'cpu',
  elapsed_secs: 0.1, before_pct: 1.2356, subtree_exploit_pct: 0.47,
  target_exploit_pct: 0.05, suit_twins: 1, applied: false, can_undo: false, error: '',
};
const done = {
  ...live, state: 'done', iteration: 94, subtree_exploit_pct: 0.049,
  applied: true, can_undo: true, undo_label: label,
};
const idle = { state: 'idle', can_undo: false };
const stopped = { ...live, state: 'stopped', subtree_exploit_pct: live.before_pct };
let status = idle, answer;
globalThis.fetch = async (url, opts) => {
  const name = url.split('/').pop();
  calls.push([name, opts.method, opts.body && JSON.parse(opts.body)]);
  assert.equal(url, '/api/subgame/' + name);
  if (answer) return answer(name);
  if (name === 'solve') status = live;
  if (name === 'stop') status = stopped;
  if (name === 'undo') status = idle;
  return reply(200, status);
};
for (const [view, level] of [[action, undefined], [action, 65], [{ ...action, players: [{}, {}, {}] }, 66],
  [{ ...action, players: [{}, {}, {}, {}] }, 66]]) {
  panel.node(view, turn, level, spot);
  assert(!visible(host));
}
assert.deepEqual(calls, []);
for (const [view, path] of [[action, []], [{ ...action, node_type: 'terminal' }, turn], [{ ...chance, pot: 70 }, line]]) {
  panel.node(view, path, 66, spot);
  assert(!visible(host));
}
panel.node(chance, line, 66, spot);
assert(visible(host) && visible(panel.go) && !panel.go.disabled);
assert.equal(host.querySelector('input'), null); // nothing to set: the server knows how far to go
panel.main({ state: 'running' });
assert(!visible(host));
panel.main({ state: 'stopped' });
assert(visible(host));
// a tree nothing was solved on yet: SOLVE comes first
panel.main({ state: 'ready', tree: {}, iteration: 0 });
assert(!visible(host));
panel.main({ state: 'done', tree: {}, iteration: 40 });
assert(visible(host));
panel.loading();
await panel.go.click();
assert(!calls.some(c => c[0] === 'solve'));
panel.node(action, turn, 66, spot);
await panel.go.click();
await until('first measurement', () => panel.running);
assert.deepEqual(calls.find(c => c[0] === 'solve'), ['solve', 'POST',
  { path: turn }]);
assert(visible(panel.stop) && !visible(panel.go) && !visible(panel.undo));
assert.equal(panel.summary.textContent, '1.24% → 0.47% of the pot');
// one that begins from nothing is worse at first
status = { ...live, subtree_exploit_pct: 3.1 };
await until('worse at first', () => panel.summary.textContent === '1.24% → … of the pot');
status = live;
await until('better again', () => panel.summary.textContent === '1.24% → 0.47% of the pot');
panel.node(chance, line, 66, spot); // viewing a different line does not retarget the job
assert(panel.summary.textContent.startsWith(label + ': '));
assert.equal(host.querySelector('img'), null);
status = done;
await until('completion refresh', () => changes.at(-1) === true);
assert.deepEqual(changes, [false, true]);
panel.node(action, turn, 66, spot);
assert.equal(panel.summary.textContent, 'off by 1.24% of the pot before, 0.05% now');
// the line and all that follows it is newer than the locks, the rest is not
assert(panel.covers(turn) && panel.covers([...turn, { type: 'action', index: 1 }]));
assert(!panel.covers(line) && !panel.covers([...line, { type: 'card', card: '9c' }]));
// another tree on the page (other bet sizes): this row is about the solve, and is back with it
panel.hide();
assert(!visible(host) && panel.go.disabled && panel.covers(turn));
panel.node(action, turn, 66, spot);
assert(visible(panel.undo) && !visible(panel.stop) && !panel.go.disabled);
assert.equal(panel.undo.getAttribute('data-tip'), 'Puts back the play from before this was solved further: ' + label);
await panel.undo.click();
await until('undo refresh', () => changes.length === 3);
assert.equal(changes.at(-1), true);
assert.deepEqual(calls.at(-1), ['undo', 'POST', undefined]);
assert(!visible(panel.undo) && !panel.covers(turn));
await panel.go.click();
await until('second run', () => panel.running);
panel.node(action, [], 66, spot);
assert(visible(host) && visible(panel.stop) && !visible(panel.go));
await panel.stop.click();
await until('stop', () => !panel.running);
assert.deepEqual(calls.at(-1), ['stop', 'POST', undefined]);
assert(!visible(host));
assert.deepEqual(changes.slice(-2), [false, false]);
panel.node(action, turn, 66, spot);
assert.equal(panel.summary.textContent, 'stopped, nothing changed');
status = { ...done, iteration: 500, subtree_exploit_pct: 0.1 };
await panel.request('read'); // (solved further in another window)
assert.match(panel.summary.textContent, /0\.10% now$/);
assert.equal(changes.length, 6);
status = { ...done, iteration: 0, applied: false, before_pct: 0.049 };
await panel.request('read');
assert.match(panel.summary.textContent, /^already this accurate/);
assert(visible(panel.undo));
panel.clear();
assert(visible(host) && !visible(panel.undo) && panel.summary.textContent === '');
answer = () => ({ ok: false, status: 400, text: async () => 'no compatible hands' });
await panel.go.click();
await until('path error', () => panel.error.textContent.includes('no compatible hands'));
assert(!panel.go.disabled);
answer = () => reply(200, { ...stopped, error: '<script>boom()</script>' });
await panel.request('read');
assert.equal(host.querySelector('script'), null);
assert.equal(panel.error.textContent, '<script>boom()</script>');
let release;
answer = () => new Promise(resolve => { release = resolve; });
const old = panel.request('solve', { path: turn });
panel.reset(); // previous session's response arrives after BUILD or LOAD
release(reply(200, done));
await old;
await wait(5);
assert(!visible(host) && !visible(panel.undo));
assert.equal(changes.length, 6);
// a line found accurate as it is needs no OLD SOLVE either; UNDO of a change takes that back too
{
  const last = new Subgame(host, () => {});
  const deeper = [...turn, { type: 'action', index: 1 }];
  const solve = async (path, end) => {
    last.node(action, path, 66, spot);
    await until('read', () => !last.reading);
    answer = name => reply(200, { ...(name === 'solve' ? live : end), path });
    await last.request('solve', { path });
    await until('end', () => !last.running && last.info.state === 'done');
  };
  const short = { ...done, iteration: 0, applied: false };
  answer = () => reply(200, idle);
  await solve(line, short);
  await solve(turn, done);
  await solve(deeper, short);
  assert(last.covers(line) && last.covers(turn) && last.covers(deeper));
  answer = () => reply(200, idle);
  await last.request('undo');
  assert.deepEqual(last.lines, [line]);
  await solve(turn, { ...done, applied: false }); // rounds, and nothing better
  assert.deepEqual(last.lines, [line]);
}
// after a rest at a point the row says how far off the play is, and of leftovers
{
  const row = new Subgame(host, () => {});
  const at = state => ({ ...action, state });
  const asked = () => calls.filter(c => c[0] === 'look').map(c => c[2].path);
  const from = asked().length, now = () => asked().slice(from);
  let off = { pct: 1.342, hands: '' };
  answer = name => reply(200, name === 'look' ? { state: 's1', ...off } : idle);
  row.node(at('s1'), turn, LOOK_LEVEL - 1, spot); // an older server
  await wait(800);
  row.node(at('s1'), line, LOOK_LEVEL, spot);
  row.node(at('s1'), turn, LOOK_LEVEL, spot); // passed through: only a rest asks
  assert.equal(row.summary.textContent, '');
  await until('how far off', () => row.summary.textContent !== '');
  assert.equal(row.summary.textContent, 'rough: off by 1.34% of the pot');
  assert.equal(row.summary.getAttribute('data-tip'), OFF_TIP);
  assert(!visible(row.hands) && visible(row.go));
  assert.deepEqual(now(), [turn]);
  // a step away and back asks nothing again; a new solve or lock does
  row.loading();
  row.node(at('s1'), line, LOOK_LEVEL, spot);
  assert.equal(row.summary.textContent, '');
  assert.equal(row.summary.getAttribute('data-tip'), null);
  row.node(at('s1'), turn, LOOK_LEVEL, spot);
  assert.equal(row.summary.textContent, 'rough: off by 1.34% of the pot');
  await wait(800);
  assert.deepEqual(now(), [turn]);
  off = { state: 's2', pct: 0.21, hands: 'BB takes "Bet" <b>only</b> 0.3% of the time' };
  row.node(at('s2'), turn, LOOK_LEVEL, spot);
  await until('the new solve', () => row.summary.textContent === 'fine: off by 0.21% of the pot');
  assert(visible(row.hands));
  assert.equal(row.hands.dataset.tip, off.hands);
  // nothing is asked while the solve runs, nor said of numbers from another one
  row.main({ state: 'running' });
  row.node(at('s3'), turn, LOOK_LEVEL, spot);
  await wait(800);
  assert.equal(now().length, 2);
  row.main({ state: 'done', tree: {}, iteration: 40 });
  await until('asked after it', () => now().length === 3);
  await wait(20);
  assert.equal(row.summary.textContent, '');
  // a step away hangs up: a late answer is dropped
  let late;
  answer = name => (name === 'look' ? new Promise(resolve => { late = resolve; }) : reply(200, idle));
  row.node(at('s4'), turn, LOOK_LEVEL, spot);
  await until('asked', () => late);
  const { signal } = row.looking;
  assert(!signal.aborted);
  row.node(at('s4'), line, LOOK_LEVEL, spot);
  assert(signal.aborted);
  late(reply(200, { state: 's4', pct: 3, hands: '' }));
  await wait(20);
  assert.equal(row.summary.textContent, '');
  row.reset();
}
{
  // a page that was opened after a line was solved further: the server knows the last one, UNDO takes it back
  answer = null;
  status = done;
  const told = [], fresh = new Subgame(host, changed => told.push(changed));
  fresh.node(action, line, 66, spot);
  await until('it reads how things stand', () => fresh.covers(turn));
  assert(!fresh.covers(line));
  assert.deepEqual(told, [false]);
  fresh.undo.click();
  await until('undone', () => !fresh.covers(turn));
  fresh.reset();
}
assert(!calls.some(([name, method]) => method !== (name === 'status' ? 'GET' : 'POST')));
console.log('subgame: gating, form, how far off, progress, cursor changes, escaping, undo, stop, errors and stale replies passed');
