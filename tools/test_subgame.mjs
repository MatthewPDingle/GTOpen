// Run the actual markup, event handlers, HTTP client and polling in a small DOM.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait } from './mini_dom.mjs';
import { Subgame } from '../web/js/subgame.js';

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
for (const [view, level] of [[action, undefined], [action, 58], [{ ...action, players: [{}, {}, {}] }, 59],
  [{ ...action, players: [{}, {}, {}, {}] }, 59]]) {
  panel.node(view, turn, level, spot);
  assert(!visible(host));
}
assert.deepEqual(calls, []);
for (const [view, path] of [[action, []], [{ ...action, node_type: 'terminal' }, turn], [{ ...chance, pot: 70 }, line]]) {
  panel.node(view, path, 59, spot);
  assert(!visible(host));
}
panel.node(chance, line, 59, spot);
assert(visible(host) && !visible(panel.body));
panel.main({ state: 'running' });
assert(!visible(host));
panel.main({ state: 'stopped' });
assert(visible(host) && !visible(panel.body));
panel.node(action, turn, 59, spot);
await panel.toggle.click();
assert.equal(panel.toggle.getAttribute('aria-expanded'), 'true');
assert(visible(panel.body));
assert.equal(panel.target.value, '0.05');
assert.equal(panel.rounds.value, '500');
panel.rounds.value = '2.5';
await panel.form.fire('submit');
assert(panel.error.textContent.includes('whole number'));
panel.rounds.value = '500';
panel.loading();
await panel.form.fire('submit');
assert(!calls.some(c => c[0] === 'solve'));
panel.node(action, turn, 59, spot);
await panel.form.fire('submit');
await until('first measurement', () => panel.running);
assert.deepEqual(calls.find(c => c[0] === 'solve'), ['solve', 'POST',
  { path: turn, max_iterations: 500, target_exploit_pct: 0.05, engine: 'auto' }]);
assert(visible(panel.stop) && !visible(panel.form) && !visible(panel.undo));
assert.match(panel.summary.textContent, /iter 13 · 0\.47%/);
assert.match(panel.result.textContent, /This node \+ 1 suit equivalent/);
panel.node(chance, line, 59, spot); // viewing a different line does not retarget the job
assert(panel.result.textContent.includes(label));
assert.equal(host.querySelector('img'), null);
status = done;
await until('completion refresh', () => changes.at(-1) === true);
assert.deepEqual(changes, [false, true]);
panel.node(action, turn, 59, spot);
assert.match(panel.result.textContent, /1\.2356% → 0\.049% of node pot/);
assert(!visible(panel.summary));
await panel.toggle.click();
assert(visible(panel.summary) && !visible(panel.body));
assert.equal(panel.summary.textContent, '1.2356% → 0.049%');
await panel.toggle.click();
assert(visible(panel.undo) && !visible(panel.stop) && !panel.go.disabled);
assert.equal(panel.undo.title, 'Restore ' + label);
await panel.undo.click();
await until('undo refresh', () => changes.length === 3);
assert.equal(changes.at(-1), true);
assert.deepEqual(calls.at(-1), ['undo', 'POST', undefined]);
assert(!visible(panel.undo));
await panel.form.fire('submit');
await until('second run', () => panel.running);
panel.node(action, [], 59, spot);
assert(visible(host) && visible(panel.stop) && !visible(panel.form));
await panel.stop.click();
await until('stop', () => !panel.running);
assert.deepEqual(calls.at(-1), ['stop', 'POST', undefined]);
assert(!visible(host));
assert.deepEqual(changes.slice(-2), [false, false]);
panel.node(action, turn, 59, spot);
assert.match(panel.result.textContent, /Stopped\. No change/);
status = { ...done, iteration: 500, subtree_exploit_pct: 0.1 };
await panel.request('read');
assert.match(panel.result.textContent, /Target not reached/);
status = { ...done, iteration: 0, applied: false, before_pct: 0.049 };
await panel.request('read');
assert.match(panel.result.textContent, /Already at target/);
assert(visible(panel.undo));
panel.clear();
assert(visible(host) && !visible(panel.undo) && !visible(panel.body));
answer = () => ({ ok: false, status: 400, text: async () => 'no compatible hands' });
await panel.form.fire('submit');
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
assert.equal(changes.length, 5);
assert(!calls.some(([name, method]) => method !== (name === 'status' ? 'GET' : 'POST')));
console.log('subgame: gating, form, progress, cursor changes, escaping, undo, stop, errors and stale replies passed');
