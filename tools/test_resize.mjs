// Browse's "other bet sizes" box (web/js/resize.js): what typed sizes mean,
// what the comparison says, when it runs and what ends it, and the step to a
// solved menu and back.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const toasted = { classList: { add() {}, remove() {}, toggle() {} } };
let seen = () => {}; // the window is looked at again
globalThis.document = {
  addEventListener(type, f) { if (type === 'visibilitychange') seen = f; }, createElement: () => ({ style: {}, classList: { add() {}, remove() {}, toggle() {} } }),
  getElementById: id => (id === 'toast' ? toasted : null), querySelector: () => null, querySelectorAll: () => [], documentElement: { style: {} },
  scrollingElement: {}, activeElement: null, hidden: false,
};
globalThis.localStorage = { getItem: () => null, setItem() {} };
const { readMenus, menuName, against, verdict, initResize, canResize, SIZES_LEVEL, THREE_SIZES_LEVEL, THREE_MODELS_LEVEL, USUAL } = await import('../web/js/resize.js');
const { NEEDS_SERVER_LEVEL } = await import('../web/js/version.js');
assert.ok(SIZES_LEVEL <= NEEDS_SERVER_LEVEL, 'the page asks for a server that can do it');
assert.equal(THREE_SIZES_LEVEL, 76);
assert.ok(THREE_SIZES_LEVEL <= THREE_MODELS_LEVEL && THREE_MODELS_LEVEL <= NEEDS_SERVER_LEVEL);

// one solve per word; a plus puts sizes in one menu
assert.deepEqual(readMenus(USUAL), ['25', '33', '50', '75', '125']);
assert.deepEqual(readMenus('33, 75%  33 + 75'), ['33', '75', '33 75']);
assert.deepEqual(readMenus('50 50 a 2.5x'), ['50', 'a', '2.5x']);
for (const bad of ['', '  ', 'abc', '-5', '0', '33+', '5..5', '<b>', 'a300', 'e', '2e']) assert.equal(readMenus(bad), null, bad);
assert.equal(menuName('33 75'), '33% + 75%');
assert.equal(menuName('a'), 'all-in');
assert.equal(menuName('2.5x'), '2.5x');

// against the solve: a gap the two solves cannot tell is not a number
const st = { ev: 10, gap: 0.02, running: false, best: 1, rows: [
  { menu: '33', ev: 10.01, gap: 0.01, tie: false },
  { menu: '75', ev: 10.5, gap: 0.01, tie: false },
] };
assert.deepEqual(against(st, st.rows[0]), { text: 'about the same', level: true });
assert.deepEqual(against(st, st.rows[1]), { text: '+0.50', level: false });
assert.equal(against(st, { ev: 9, gap: 0.01 }).text, '\u22121.00');

assert.equal(verdict(st, 'BB'), 'Best here: 75%, 0.50 better for BB than the sizes in the solve.');
assert.equal(verdict({ ...st, running: true }, 'BB'), '', 'nothing is best before all are done');
const tied = { ...st, rows: [{ ...st.rows[0], ev: 10.495, tie: true }, st.rows[1], { menu: '125', ev: 9, gap: 0.01 }] };
assert.match(verdict(tied, 'BB'), /Best here: 75% \(33% too close to tell apart from it\)/);
assert.match(verdict({ ...tied, rows: tied.rows.slice(0, 2) }, 'BB'), /too close to tell apart/);
assert.match(verdict({ ...st, best: 0, rows: [st.rows[0]] }, 'BB'), /^33% is no better than/);
assert.match(verdict({ ...st, rows: [st.rows[0], { ...st.rows[1], same: ['a'] }] }, 'BB'), /^Best here: 75% \/ all-in, 0\.50 better/, 'two sizes, one bet');
for (const s of [verdict(st, 'BB'), verdict(tied, 'BB')]) assert.doesNotMatch(s, /exploit/i);

const act = (...i) => i.map(index => ({ type: 'action', index }));

// ----- the box -----
{
  // a clock that goes on when the test says so
  const real = { set: globalThis.setTimeout, clear: globalThis.clearTimeout };
  let now = 0, timers = [];
  globalThis.setTimeout = (f, ms = 0) => { const t = { at: now + ms, f }; timers.push(t); return t; };
  globalThis.clearTimeout = t => { timers = timers.filter(x => x !== t); };
  const settle = async () => { for (let i = 0; i < 12; i++) await new Promise(r => setImmediate(r)); };
  const pass = async ms => {
    const end = now + ms;
    for (;;) {
      await settle();
      const next = timers.filter(t => t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!next) break;
      timers = timers.filter(t => t !== next);
      now = next.at;
      next.f();
    }
    now = end;
    await settle();
  };

  // the server: one job, which it lets go of when the solve changes
  const none = { id: 0, running: false, rows: [], menus: [] };
  const server = { job: none, state: 's/1/0', ids: 6, unasked: 'starts', refuse: null, sent: [], wait: 0 };
  const row = (menu, ev, more) => ({ menu, same: [], actions: [`Bet ${menu}`], freqs: [0.4], ev, gap: 0.01, tie: false, kept: true, ...more });
  const change = more => { server.job = { ...server.job, ...more }; };
  globalThis.fetch = async (url, { method, body }) => {
    const ask = body ? JSON.parse(body) : null;
    if (method === 'POST') server.sent.push([url.replace('/api/resize', '') || '/', ask]);
    if (url === '/api/resize' && method === 'POST') {
      if (server.wait) await new Promise(r => setTimeout(r, server.wait));
      if (server.refuse) return { ok: false, status: 400, text: async () => server.refuse };
      if (ask.by_itself && server.unasked === 'nothing') return { ok: true, json: async () => none };
      server.job = { id: ++server.ids, running: true, state: server.state, menus: ask.menus, at: 0, exploit_pct: null, target_pct: 0.15,
        pot: 20, ev: 10, gap: 0.01, own: { actions: ['Bet 13 (66%)'], freqs: [0.31] }, rows: [], best: null, error: '' };
    } else if (url === '/api/resize/stop' && ask.id === server.job.id) change({ running: false, exploit_pct: null });
    const reply = server.job.state === server.state ? server.job : none;
    return { ok: true, json: async () => reply };
  };
  const sent = () => server.sent.splice(0);
  const asked = () => sent().filter(([url]) => url === '/').map(([, ask]) => ask);

  // enough of a page for one box
  const el = { html: '', parts: {}, hidden: false, classList: { add: () => { el.hidden = true; }, remove: () => { el.hidden = false; }, toggle() {} },
    get innerHTML() { return this.html; }, set innerHTML(html) { this.html = html; this.parts = {}; },
    querySelector(q) {
      const [, id, show] = /^#(.+)$|^\[(data-show="\d+")\]$/.exec(q);
      if (!this.html.includes(id ? `id="${id}"` : show)) return null;
      return this.parts[q] ||= { id: id || '', dataset: { show: show?.match(/\d+/)[0] }, innerHTML: '', on: {}, value: '', selectionStart: 2, selectionEnd: 2,
        addEventListener(type, f) { this.on[type] = f; }, focus() { document.activeElement = this; }, setSelectionRange(...at) { this.cursor = at; } };
    },
    querySelectorAll() { return [...this.html.matchAll(/data-show="\d+"/g)].map(m => this.querySelector(`[${m[0]}]`)); } };
  const text = () => (el.hidden ? '' : `${el.html} ${el.parts['#rz-run']?.innerHTML || ''}`.replace(/<[^>]*>/g, ' ').replace(/&#39;/g, "'").replace(/\s+/g, ' ').trim());
  const button = q => new RegExp(`<button[^>]*${q.startsWith('#') ? `id="${q.slice(1)}"` : q.slice(1, -1)}[^>]*>([^<]*)<`).exec(el.html);
  const label = q => (button(q) ? button(q)[1] + (/ disabled/.test(button(q)[0]) ? ' (off)' : '') : null);
  const press = q => { assert.ok(button(q) && !/off/.test(label(q)), `${q}: ${label(q)}`); el.querySelector(q).on.click(); };
  const type = value => { const box = el.querySelector('#rz-sizes'); box.value = value; box.on.input(); };
  const rows = () => [...el.html.matchAll(/<tr class="[^"]*"><th scope="row">(.*?)<\/tr>/g)].map(m => m[1].replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim());

  const did = [];
  let running = false, onScreen = true;
  const box = initResize(el, { posLabel: p => ['BB', 'BTN', 'CO'][p], level: () => THREE_MODELS_LEVEL, running: () => running, onScreen: () => onScreen,
    show: at => did.push(at), back: () => did.push('back'), reread: () => did.push('reread') });
  const hands = [{ reach: 1 }];
  const view = more => ({ node_type: 'action', street: 1, player: 1, solve: 's', state: server.state,
    actions: [{ kind: 'check' }, { kind: 'bet' }], players: [{ hands }, { hands }], ...more });
  const at = act(0), other = act(1);

  // not for four players and an older server (no view), nor where
  // nobody acts or no hand gets to
  for (const v of [null, view({ node_type: 'chance' }), view({ players: [{ hands }, { hands: [{ reach: 0 }] }] })]) {
    box.update(v, at);
    assert.equal(text(), '');
  }
  box.update(view(), at);
  assert.equal(text(), "▸ Other bet sizes BTN's bet here ?");
  await pass(5000);
  assert.deepEqual(sent(), [], 'folded it asks for nothing');

  // ----- pressed for (on the flop nothing starts by itself) -----
  const flop = view({ street: 0 });
  box.update(flop, at);
  press('#rz-toggle');
  await pass(5000);
  assert.deepEqual(sent(), []);
  assert.match(el.innerHTML, /data-tip-click[^>]* data-tip="[^"]*Both players keep the ranges they bring here, [^"]*not the whole game with them/);
  type('33+');
  press('#rz-go');
  assert.match(text(), /Give sizes in percent of the pot/);
  type('33 75 a');
  press('#rz-go');
  assert.equal(label('#rz-go'), 'STOP', 'at once, before the server has said a word');
  await settle();
  assert.deepEqual(sent(), [['/', { path: at, solve: 's', menus: ['33', '75', 'a'], by_itself: false }]]);
  assert.doesNotMatch(text(), /Give sizes/);
  assert.match(text(), /solving 33% \(1\/3\)/);
  // while it runs only the line about it changes: the cursor and a tip stay
  const typing = el.querySelector('#rz-sizes');
  change({ exploit_pct: 0.4212 });
  await pass(400);
  assert.match(text(), /solving 33% \(1\/3\): accurate to 0\.42% of the pot, going to 0\.15%/);
  assert.equal(el.querySelector('#rz-sizes'), typing);
  // the first is done: it can be looked at while the next is solved
  document.activeElement = typing;
  change({ rows: [row('33', 10.3)], best: 0, at: 1, exploit_pct: null });
  await pass(400);
  assert.match(text(), /solving 75% \(2\/3\)/);
  assert.deepEqual(rows(), ['in the solve 10.00 31%', '33% 10.30 +0.30 40% SHOW']);
  assert.equal(document.activeElement, el.querySelector('#rz-sizes'), 'drawn again with the cursor where it was');
  assert.deepEqual(document.activeElement.cursor, [2, 2]);
  press('[data-show="0"]');
  await settle();
  assert.deepEqual(did.splice(0), [{ id: 7, row: 0, i: 0, path: at, name: 'BTN bets 33%' }]);
  box.showing(0);
  assert.equal(label('[data-show="0"]'), null);
  assert.match(rows()[1], /shown$/);
  box.showing(0, true);
  assert.equal(text(), '', 'further down that tree there is no box');
  box.showing(null);
  change({ rows: [row('33', 10.3), row('75', 10.6)], best: 1, at: 2 });
  await pass(400);
  assert.match(text(), /solving all-in \(3\/3\)/);
  assert.equal(rows().length, 3);
  assert.doesNotMatch(text(), /best|better/i, 'nothing is best before all are done');
  change({ running: false, rows: [row('33', 10.3), row('75', 10.6, { same: ['a'], actions: ['All-in 90'] })] });
  await pass(400);
  assert.equal(label('#rz-go'), 'COMPARE');
  assert.deepEqual(rows().slice(1), ['33% 10.30 +0.30 40% SHOW', '75% / all-in same bet best 10.60 +0.60 40% SHOW']);
  assert.match(el.html, /data-tip="All-in 90"/);
  assert.match(text(), /Best here: 75% \/ all-in, 0\.60 better for BTN than the sizes in the solve\./);
  await pass(5000);
  assert.deepEqual(sent(), [], 'over is over');

  // a step away and back loses nothing, and asks for nothing
  box.update(view({ street: 0 }), other);
  assert.deepEqual(rows(), []);
  box.update(view({ street: 0 }), at);
  assert.equal(rows().length, 3);
  // another request since: the server let go of these solves, so SHOW has the
  // size solved again and the table stays
  server.job = { ...none, id: 40, state: server.state };
  press('[data-show="1"]');
  await settle();
  assert.deepEqual(sent(), [['/', { path: at, solve: 's', menus: ['75'], by_itself: false }]]);
  assert.match(text(), /solving 75%$/);
  assert.deepEqual([rows().length, label('#rz-go'), label('[data-show="0"]')], [3, 'STOP', 'SHOW (off)']);
  assert.match(rows()[2], /solving$/);
  assert.deepEqual(did, []);
  change({ running: false, rows: [row('75', 10.61)], best: 0 });
  await pass(400);
  assert.deepEqual(did.splice(0), [{ id: 8, row: 0, i: 1, path: at, name: 'BTN bets 75%' }]);
  assert.equal(rows()[2], '75% / all-in same bet best 10.60 +0.60 40% SHOW');
  press('[data-show="1"]'); // held now
  await settle();
  assert.deepEqual([did.splice(0).length, sent()], [1, []]);

  // with a solved menu on the page COMPARE goes back to the solve first
  box.showing(1);
  type('50');
  press('#rz-go');
  assert.deepEqual(did.splice(0), ['back']);
  await settle();
  change({ rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  sent();

  // STOP names what it ends, and what is done stays
  press('#rz-go');
  await settle();
  assert.deepEqual(sent(), [['/stop', { id: 9 }]]);
  assert.deepEqual([label('#rz-go'), rows().length], ['COMPARE', 2]);
  // pressed before the server has answered: ended when its number is known
  server.wait = 300;
  press('#rz-go');
  await settle();
  press('#rz-go');
  assert.equal(label('#rz-go'), 'COMPARE');
  await pass(300);
  assert.deepEqual(sent().slice(1), [['/stop', { id: 10 }]]);
  server.wait = 0;

  // walking on ends it too; what was done by then is there on the way back
  press('#rz-go');
  await settle();
  change({ rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  sent();
  box.update(flop, other);
  await settle();
  assert.deepEqual(sent(), [['/stop', { id: 11 }]]);
  box.update(flop, at);
  assert.deepEqual([label('#rz-go'), rows().length], ['COMPARE', 2]);

  // a sentence of the server, without its number
  server.refuse = 'This decision, or one after it, is locked.';
  press('#rz-go');
  await settle();
  assert.match(text(), /COMPARE This decision, or one after it, is locked\./);
  server.refuse = null;

  // ----- other windows, locks and solves -----
  press('#rz-go');
  await settle();
  change({ rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  server.job = { ...server.job, id: 77, rows: [row('125', 77.7)] }; // about another decision
  await pass(400);
  assert.match(text(), /Another window asked for something else, so this ended\./);
  assert.deepEqual([rows().length, /77\.70/.test(text())], [2, false], 'its own numbers stay, not the ones of that window');
  sent();
  await pass(5000);
  assert.deepEqual(sent(), [], 'and it leaves that window alone');

  // a lock: the page reads the decision again, and the server ends the work
  press('#rz-go');
  await settle();
  change({ rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  assert.equal(rows().length, 2);
  server.state = 's/1/1';
  box.update(view({ street: 0 }), at);
  assert.equal(label('#rz-go'), 'STOP');
  await pass(400);
  assert.match(text(), /The solve has changed, so this ended\./);
  assert.deepEqual([label('#rz-go'), rows().length], ['COMPARE', 0]);
  // numbers that were done go when the decision is read again
  press('#rz-go');
  await settle();
  change({ running: false, rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  assert.equal(rows().length, 2);
  box.update(view({ street: 0 }), at);
  assert.equal(rows().length, 2, 'the same solve, read again');
  server.state = 's/1/2';
  box.update(view({ street: 0 }), at);
  assert.equal(rows().length, 0);
  box.update(view({ street: 0 }), other);
  box.update(view({ street: 0 }), at);
  assert.equal(rows().length, 0, 'nor do they come back');

  // solved again somewhere else: the page has not seen it, so it reads anew
  server.state = 's/2/0';
  press('#rz-go');
  await settle();
  assert.deepEqual(did.splice(0), ['reread']);
  box.update(view({ street: 0 }), at);
  change({ running: false, rows: [row('50', 10.2)], best: 0 });
  await pass(400);
  assert.deepEqual([rows().length, did], [2, []]);

  // the solve is started again: what was compared is old, and the box says why
  // it has to wait, as WHY and the street reports do
  box.showing(0);
  running = true;
  box.sync();
  assert.deepEqual(did.splice(0), ['back']);
  assert.deepEqual([rows().length, label('#rz-go')], [0, 'COMPARE (off)']);
  assert.match(text(), /A solve is running\. Other bet sizes can be compared when it stops or finishes\./);
  sent();
  el.querySelector('#rz-sizes').on.keydown({ key: 'Enter' });
  await settle();
  assert.deepEqual(sent(), []);
  box.update(view({ street: 0 }), other);
  box.update(view({ street: 0 }), at);
  assert.equal(rows().length, 0, 'also away and back');
  await pass(5000);
  assert.deepEqual(sent(), []);
  server.state = 's/3/0';
  running = false;
  box.sync();
  box.update(view({ street: 0 }), at);
  assert.deepEqual([rows().length, label('#rz-go')], [0, 'COMPARE']);
  assert.doesNotMatch(text(), /A solve is running/);

  // ----- by itself, on the turn and river -----
  type('25 50');
  box.update(view(), other);
  await pass(600);
  assert.deepEqual(sent(), [], 'not before a rest');
  box.update(view(), at);
  await pass(600);
  assert.deepEqual(sent(), [], 'nor by walking past');
  await pass(200);
  assert.deepEqual(asked(), [{ path: at, solve: 's', menus: ['25', '50'], by_itself: true }]);
  assert.match(text(), /solving 25% \(1\/2\)/);
  change({ rows: [row('25', 10.3)], best: 0, at: 1 });
  await pass(400);
  // half a comparison nobody pressed for is not kept: it starts again there
  box.update(view(), other);
  await settle();
  assert.deepEqual(sent().map(x => x[0]), ['/stop']);
  box.update(view(), at);
  assert.equal(rows().length, 0);
  await pass(700);
  assert.equal(asked().length, 1);
  change({ running: false, rows: [row('25', 10.3), row('50', 10.1)], best: 0 });
  await pass(400);
  box.update(view(), other);
  box.update(view(), at);
  await pass(5000);
  assert.deepEqual([rows().length, asked().length], [3, 0], 'a whole one is');

  // too much to start unasked, busy, refused or taken over: no word, the button is there
  const unseen = () => act(...Array(++server.ids).fill(0));
  const quiet = async () => { box.update(view(), unseen()); await pass(700); };
  server.unasked = 'nothing';
  await quiet();
  assert.deepEqual([asked().length, label('#rz-go'), rows().length], [1, 'COMPARE', 0]);
  server.unasked = 'starts';
  server.refuse = 'This decision is locked.';
  await quiet();
  server.refuse = null;
  assert.deepEqual([asked().length, label('#rz-go'), /locked/.test(text())], [1, 'COMPARE', false]);
  await quiet();
  change({ rows: [row('25', 10.3)] });
  await pass(400);
  server.job = { ...none, id: 500, state: server.state };
  await pass(400);
  assert.deepEqual([label('#rz-go'), rows().length, /window/.test(text())], ['COMPARE', 0, false]);
  // not on another tab, and not in a window nobody sees, but back there
  sent();
  const back = unseen();
  onScreen = false;
  box.update(view(), back);
  await pass(5000);
  assert.deepEqual(sent(), []);
  onScreen = true;
  box.update(view(), back); // (the tab reads the decision again)
  await pass(700);
  assert.equal(asked().length, 1);
  document.hidden = true;
  await quiet();
  seen();
  await pass(5000);
  assert.deepEqual(asked(), []);
  document.hidden = false;
  seen();
  await pass(700);
  assert.equal(asked().length, 1);
  // once: what came to nothing is not tried again there, nor over a typed size
  seen();
  await pass(5000);
  box.update(view(), at);
  box.update(view(), unseen());
  type('40');
  seen();
  await pass(5000);
  assert.deepEqual(asked(), []);
  type('25 50');
  // not beside a solve, also one that starts during the rest, but when it has ended
  box.update(view(), unseen());
  await pass(300);
  running = true;
  box.sync();
  await pass(700);
  await quiet();
  assert.deepEqual(sent(), []);
  running = false;
  box.sync();
  await pass(700);
  assert.equal(asked().length, 1);
  // folded away it ends
  press('#rz-toggle');
  await settle();
  assert.deepEqual(sent().map(x => x[0]), ['/stop']);
  box.update(null, []);
  assert.equal(text(), '');

  // A three-player node needs a solve name and state. A folded hand's
  // range stays in the spot, and the third seat can act and SHOW.
  const three = { players: [{ hands }, { hands }, { hands }], live: [true, false, true], player: 2, street: 0 };
  for (const v of [view({ ...three, solve: null }), view({ ...three, state: null }),
    view({ ...three, players: [...three.players, { hands }] })]) {
    box.update(v, at);
    assert.equal(text(), '');
  }
  sent();
  did.length = 0;
  server.state = 'mw-12/2/0';
  box.update(view({ ...three, solve: 'mw-12' }), at);
  press('#rz-toggle');
  assert.match(el.innerHTML, /All three players keep the ranges/);
  assert.match(el.innerHTML, /A player model answers each size/);
  type('50+75');
  press('#rz-go');
  await settle();
  assert.deepEqual(asked(), [{ path: at, solve: 'mw-12', menus: ['50 75'], by_itself: false }]);
  change({ running: false, rows: [row('50 75', 10.2)], best: 0 });
  await pass(400);
  press('[data-show="0"]');
  await settle();
  assert.equal(did.pop().name, 'CO bets 50% + 75%');
  server.state = 'mw-12/2/1';
  box.update(view({ ...three, solve: 'mw-12' }), at);
  assert.equal(rows().length, 0, 'a three-player lock invalidates the comparison');

  server.state = 's/10/4';
  box.update(view({ street: 0, locked: true }), other);
  assert.match(el.innerHTML, /Locks stay as you set them/);
  assert.match(el.innerHTML, /A player model answers each size at its price/);
  server.refuse = 'This decision is locked. Keep exactly its actions or unlock it and solve again.';
  press('#rz-go');
  await settle();
  assert.match(text(), /This decision is locked. Keep exactly/);
  server.refuse = null;
  box.update(view({ street: 0 }), at);
  press('#rz-go');
  await settle();
  change({ model: true, own_again: true });
  await pass(400);
  assert.match(text(), /solving the sizes in the solve, to compare with/);
  change({ own_again: false, answering: true });
  await pass(400);
  assert.match(text(), /answering the model at 50% \+ 75%/);
  change({ running: false, rows: [row('50 75', 10.1)], best: 0 });
  await pass(400);
  assert.match(text(), /with the player model/);
  assert.equal(rows().length, 2);
  box.update(null, []);
  Object.assign(globalThis, { setTimeout: real.set, clearTimeout: real.clear });
}

// ----- the page: to a solved menu, down its tree, and back to the same line -----
const { Browser } = await import('../web/js/browse.js');
{
  const b = Object.create(Browser.prototype);
  const went = [];
  Object.assign(b, { sizes: null, locksOff: false, mode: 'why', line: act(0, 1, 1), lineHistory: ['kept'], lockSel: new Set(['AA']),
    refresh() { went.push(this.path); } });
  b.showSizes({ id: 3, row: 1, i: 1, path: act(0), name: 'BB bets 75%' });
  assert.equal(b.mode, 'strategy', 'WHY reads the loaded solve');
  assert.equal(b.lockSel.size, 0);
  assert.deepEqual(b.line, act(0));
  // another menu from there keeps the first line to go back to
  b.showSizes({ id: 3, row: 0, i: 0, path: act(0), name: 'BB bets 33%' });
  b.path = act(0, 1);
  b.backToSolve();
  assert.equal(b.sizes, null);
  assert.deepEqual([b.path, b.line, b.lineHistory], [act(0), act(0, 1, 1), ['kept']]);
  b.backToSolve();
  assert.equal(went.length, 3, 'a second step back does nothing');

  // another card (+ and −) under the decision or after it
  const [was, now] = ['9h', 'Th'].map(card => ({ type: 'card', card }));
  const below = [...act(0), was, ...act(0)], shown = { id: 3, row: 1, i: 1, path: below, name: 'BB bets 75%' };
  const deal = (at, path) => {
    Object.assign(b, { sizes: null, line: [...below, ...act(1)], lineHistory: null, path: below, refresh(how) { went.push(how?.same); } });
    b.showSizes(shown);
    b.path = path;
    b.line = path;
    b.dealCard(at, now.card);
  };
  deal(1, [...below, ...act(2)]);
  assert.equal(b.sizes, null, 'before the decision: the sizes were solved on the card before');
  assert.deepEqual([b.path, b.line], [[...act(0), now, ...act(0)], [...act(0), now, ...act(0, 1)]], 'the same decision of the solve, and its own line');
  assert.equal(went.at(-1), false, 'with the actions of the solve');
  deal(4, [...below, ...act(2), was, ...act(0)]);
  assert.equal(b.sizes.row, 1, 'after it: still the other sizes');
  assert.deepEqual(b.path, [...below, ...act(2), now, ...act(0)]);
  assert.equal(went.at(-1), true);
  b.sizes = null;

  // the line above the grid says which of the two is on screen
  b.sizesNote = { style: {}, innerHTML: '', querySelector: () => null };
  const note = name => { b.sizes = name && { name }; b.renderSizesNote(); return b.sizesNote.innerHTML.replace(/<[^>]*>/g, ' ').trim(); };
  assert.match(note('BB bets 75%'), /^OTHER SIZES +BB bets 75%, solved again from that decision with the ranges both players bring there\. +BACK TO THE SOLVE$/);
  assert.equal(b.sizesNote.style.display, 'flex');
  b.seats = ['SB', 'BB', 'BTN'];
  assert.match(note('BTN bets 50%'), /ranges all three players bring there/);
  b.seats = null;
  assert.equal(note(null), '');
  assert.equal(b.sizesNote.style.display, 'none');

  // what reads the loaded solve is off meanwhile
  b.view = { node_type: 'action', player: 0, players: [{}, {}], actions: [{ kind: 'check' }, { kind: 'bet' }] };
  b.player = 0;
  assert.equal(b.canPickHands(), true);
  b.sizes = { name: 'BB bets 75%' };
  assert.equal(b.canPickHands(), false);
  assert.match(b.whyBlock(), /^WHY reads the loaded solve/);
}

// what the page reads, and when it leaves the other sizes behind
{
  const node = board => ({ board: [board, '7d', '2h'], dead: [], actions: [], history: [], pot: 6, put: [0, 0], node_type: 'action', player: 0,
    players: [0, 1].map(() => ({ hands: [{ combo: 'AhAd', c1: 51, c2: 50, reach: 1, strategy: [1] }] })) });
  const calls = [], told = [];
  let gone = false;
  globalThis.fetch = async (url, { body } = {}) => {
    const ask = body ? JSON.parse(body) : null;
    if (/node$/.test(url)) calls.push([url, ask]);
    if (url === '/api/resize/node' && gone) return { ok: false, status: 409, text: async () => 'These sizes are gone.' };
    const reply = url === '/api/node' ? node('Ks') : url === '/api/resize/node' ? node('Kc') : url === '/api/locks/list' ? { locks: [], profile: [0, 0] }
      : url === '/api/status' ? { state: 'done', solves: 1 } : url === '/api/locks/history' ? { undo: [], redo: [] } : [];
    return { ok: true, json: async () => reply };
  };
  const b = Object.create(Browser.prototype);
  Object.assign(b, { els: { matrix: { style: {} }, pot: {} }, live: { st: null, reading: 0 }, sizes: null, locksOff: false, view: node('Ks'), path: act(0, 1), line: act(0, 1, 1), lineHistory: ['kept'],
    _refreshGen: 0, _exploitGen: 0, lockSel: new Set(), lockLabels: [], lockCells: new Map(), player: 0, mode: 'strategy', filterCats: new Set(), filterSuits: new Set(),
    pendingLockEdits: 0, onNodeChange: (view, path) => told.push([view.board[0], path.length, b.sizes?.row ?? null]) });
  for (const f of ['renderEmptyState', 'renderLocksBar', 'renderHistory', 'renderVillainLocks', 'renderActions', 'renderMatrix', 'renderLegend', 'renderHandsPanel',
    'buildEqCurves', 'renderEqStats', 'drawEquityChart', 'syncSegs', 'saveLockCells', 'hideHandPop', 'setLockHistory', 'dropWhy', 'clearPendingAfterSolve']) b[f] = () => {};
  const moment = () => new Promise(r => setTimeout(r, 5));
  const menu = { id: 3, row: 1, i: 1, path: act(0), name: 'BB bets 75%' };
  const read = () => [calls.splice(0), told.splice(0)];

  b.showSizes(menu);
  await moment();
  assert.deepEqual(read(), [[['/api/resize/node', { id: 3, row: 1, path: act(0) }]], [['Kc', 1, 1]]]);
  b.navigate(act(0, 1));
  await moment();
  assert.deepEqual(read()[0], [['/api/resize/node', { id: 3, row: 1, path: act(0, 1) }]], 'its own tree after the decision');
  // a step to before the decision is one in the solve, with its line as it was
  b.navigate([]);
  await moment();
  assert.deepEqual(read(), [[['/api/node', { path: [] }]], [['Ks', 0, null]]]);
  assert.deepEqual([b.sizes, b.line], [null, act(0, 1, 1)]);

  // the server let go of it (a lock, a solve, another window): the solve again
  b.showSizes(menu);
  await moment();
  b.navigate(act(0, 1));
  await moment();
  read();
  gone = true;
  b.navigate(act(0, 1, 0));
  await moment();
  assert.deepEqual(read(), [[['/api/resize/node', { id: 3, row: 1, path: act(0, 1, 0) }], ['/api/node', { path: act(0) }]], [['Ks', 1, null]]]);
  assert.equal(toasted.textContent, 'These sizes are gone. This is the solve again.');
  gone = false;

  // a lock is one of the solve: back to it at the decision the sizes were for
  b.showSizes(menu);
  await moment();
  b.navigate(act(0, 1));
  await moment();
  read();
  b.noteLockEdit();
  await b.refresh();
  assert.deepEqual(read()[0], [['/api/node', { path: act(0) }]]);
  // a solve that runs is read again as it gets better, but not in its place
  let again = 0;
  Object.assign(b, { reread: () => { again++; }, onScreen: () => true, renderLiveNote() {} });
  for (const [sizes, reads] of [[menu, 0], [null, 1]]) {
    b.sizes = sizes;
    Object.assign(b.live, { shown: 3, last: 0, took: 0, reading: 0 });
    b.followSolve({ state: 'running', solves: 1, shown_pct: 0.5, history: [] }, 0.3);
    assert.equal(again, reads);
  }
  b.sizes = menu;
  b.live = {};
  b.reset();
  assert.equal(b.sizes, null, 'another spot');
}

// ----- app.js: who the boxes are for, and the ways into Browse -----
{
  const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  const hooks = app.slice(app.indexOf('let sizesLevel = '), app.indexOf('// HANDS OF has a button per player'));
  const told = async (players, level, sizes, early = false) => {
    const out = {}, browser = { sizes, view: null, viewPath: act(0, 1) };
    new Function('browser', 'spotPlayers', 'serverLevel', 'canResize', 'browseBestSize', 'browseSizes', hooks)(browser, () => players,
      Promise.resolve(level), canResize, { update: v => { out.best = v; } }, { update: (v, path) => { out.box = v; out.path = path; }, showing: (...a) => { out.shown = a; } });
    const read = () => { browser.view = 'view'; browser.onNodeChange('view', act(0, 1)); };
    if (early) read();
    await null;
    if (!early) read();
    return out;
  };
  const [now, old] = [SIZES_LEVEL, SIZES_LEVEL - 1], path = act(0, 1);
  assert.deepEqual(await told(2, now, null), { best: 'view', box: 'view', path, shown: [null, false] });
  assert.deepEqual(await told(2, now, null, true), { best: 'view', box: 'view', path, shown: [null, false] }, 'read before the level was known');
  for (const early of [false, true]) {
    assert.deepEqual(await told(3, THREE_SIZES_LEVEL, null, early), { best: null, box: 'view', path, shown: [null, false] });
    assert.equal((await told(3, THREE_SIZES_LEVEL - 1, null, early)).box, null);
    assert.equal((await told(4, THREE_SIZES_LEVEL, null, early)).box, null);
  }
  for (const early of [false, true]) assert.equal((await told(2, old, null, early)).box, null, 'an older server');
  // other sizes on the page: "find best size" is about the solve, and this box keeps its numbers
  assert.deepEqual(await told(2, now, { i: 2, path: act(0, 1) }), { best: null, shown: [2, false] });
  assert.deepEqual(await told(2, now, { i: 2, path: act(0) }), { best: null, shown: [2, true] });

  // a card of a report and a hand of Practice are lines of the loaded solve:
  // they open there, whatever sizes were on the page
  const b = Object.create(Browser.prototype);
  Object.assign(b, { sizes: null, locksOff: false, mode: 'strategy', line: [], lineHistory: null, lockSel: new Set(), refresh() {} });
  const open = [
    app.match(/^  openLine: (path => \{[^\n]*\}),\n/m)[1], // reports
    app.match(/^function showLine\([\s\S]*?\n\}/m)[0], // Practice
  ];
  assert.match(app, /^  openLine: showLine,\n/m);
  for (const text of open) {
    b.showSizes({ id: 3, row: 0, i: 0, path: act(0), name: 'BB bets 33%' });
    new Function('browser', 'showTab', 'browseCell', `return (${text})`)(b, () => {}, () => null)(act(0, 1, 1), 0, null);
    assert.equal(b.sizes, null);
    assert.deepEqual(b.path, act(0, 1, 1));
  }
}

console.log('other bet sizes: ok');
process.exit(0); // a toast would keep it for five seconds
