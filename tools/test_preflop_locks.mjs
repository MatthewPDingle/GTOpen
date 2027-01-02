// Run with node tools/test_preflop_locks.mjs. No browser or server needed.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { El, reply, until, wait } from './mini_dom.mjs';
import { api } from '../web/js/api.js';
import {
  canLock, classAt, createPreflopLocks, discardMessage, lockRequest,
  lockStamp, percentages, pickedMix, staleText, supportsLocks,
} from '../web/js/preflop_locks.js';
import { statusChips } from '../web/js/preflop_status.js';

// The page asks for the status once a second until the answer is "done". When a
// test ends before that answer, nobody answers any more: do not let the wait
// for the next question keep this file from finishing.
const later = globalThis.setTimeout;
globalThis.setTimeout = (f, ms, ...rest) => {
  const timer = later(f, ms, ...rest);
  if (ms >= 1000) timer.unref();
  return timer;
};

const stamp = { session_id: 'game', revision: 3, locks_moved: false };
const path = [0, 0, 0, 1, 0];
const acts = [
  { kind: 'fold', label: 'Fold', freq: .49 },
  { kind: 'call', label: 'Call 1.5 bb', freq: .41 },
  { kind: 'raise', label: '3-bet 7.5 bb', freq: .10 },
];
const bb = () => ({
  kind: 'action', actor: 5, actor_pos: 'BB', actions: acts, publication: stamp,
  reach: Array(169).fill(1), strategy: acts.flatMap(a => Array(169).fill(a.freq)),
});
const lock = {
  path, actor: 5, actor_pos: 'BB', actions: acts, reachable: true,
  line: [{ actor: 3, actor_pos: 'BTN', kind: 'raise', label: 'Raise 2.5', to: 2.5 }],
};

test('all 169 cells use solver indices and the mix counts reaching combos', () => {
  const ids = Array.from({ length: 169 }, (_, i) => classAt(Math.floor(i / 13), i % 13));
  assert.equal(new Set(ids).size, 169);
  assert.deepEqual([ids[0], ids[1], ids[13], ids[168]], [168, 167, 155, 0]);
  const v = bb();
  assert.deepEqual(pickedMix(v, new Set()), [.49, .41, .10]);
  const three = new Set([168, 167, 155]); // AA, AKs, AKo
  let k = 0;
  for (const h of three) {
    for (let a = 0; a < 3; a++) v.strategy[a * 169 + h] = +(a === k);
    v.reach[h] = [1, .25, .5][k++];
  }
  assert.deepEqual(pickedMix(v, three), [6 / 13, 1 / 13, 6 / 13]);
  v.reach.fill(0);
  assert.deepEqual(pickedMix(v, three), [6 / 22, 4 / 22, 12 / 22]);
  assert.deepEqual(percentages([1, 1, 1]), [33.4, 33.3, 33.3]);
  assert.deepEqual(percentages([0, 0]), [0, 0]);
});

test('reject invalid totals and keep every action size in wire order', () => {
  for (const values of [[], [10, 20], [50, 51], [-1, 101], [NaN, 100], ['', 100], ['  ',100], [Infinity, 0]]) {
    assert.equal(lockRequest(path, values, new Set(), 'scale'), null);
  }
  for (const method of ['least_loss', 'scale']) {
    assert.deepEqual(lockRequest(path, ['70','20','10'], new Set(), method),
      { path, target: { method, freqs: [.7,.2,.1] } });
  }
  assert.equal(lockRequest(path, [0, 100], new Set([169]), 'scale'), null);
  assert.equal(lockRequest(path, [0, 100], new Set(), 'unknown'), null);
  const cursor = [1, 0], picks = new Set([168, 155]);
  const body = lockRequest(cursor, [0,25,30,45], picks, 'scale');
  cursor.pop();
  picks.clear();
  assert.deepEqual(body, { path:[1, 0], target:{ method:'hands', hands:[168,155], freqs:[0,.25,.3,.45] } });
});

test('version, generation, solvability and discard guards', () => {
  assert.equal(lockStamp(stamp), 'game.3');
  assert.equal(lockStamp({ session_id: 'g', revision: 0 }), 'g.0');
  assert.ok(supportsLocks(43, stamp));
  assert.ok(!supportsLocks(42, stamp));
  assert.ok(!supportsLocks(43, {}));
  assert.ok(!supportsLocks(43, { session_id: 'g' }));
  assert.ok(canLock(bb()));
  for (const missing of [null, { kind:'pot_share' }, { ...bb(), strategy:[] }, { ...bb(), strategy_note:'Unreachable' }]) {
    assert.ok(!canLock(missing));
  }
  assert.equal(discardMessage('Building',{}), '');
  assert.match(discardMessage('Loading',{ count:1 }), /current node lock/);
  assert.match(discardMessage('Building',{ unsaved:true, count:2 }), /unsaved solve.*2 current node locks/);
  assert.match(discardMessage('Loading',{ running:true, count:1 }), /running solve.*node lock/);
});

test('OLD SOLVE takes priority over an old gap and is cleared by a finished answer', () => {
  const moved = { ...stamp, locks_moved:true, state:'done', iteration:50, gaps:[.0001], gap_total:.0001 };
  const labels = st => statusChips(st).map(c => c.label).join(' ');
  assert.match(labels(moved), /OLD SOLVE/);
  assert.doesNotMatch(labels(moved), /done|gap/);
  assert.match(staleText(moved, false), /Re-solve/);
  assert.match(staleText(moved, false, 'BTN'), /Only BTN/);
  assert.match(staleText(moved, true), /Solving again/);
  assert.equal(staleText(stamp, false), '');
  assert.doesNotMatch(labels({ ...moved, locks_moved:false }), /OLD SOLVE/);
  // a save from before the hands were worth something else: no lock is to blame
  const old = { ...moved, old_values:true };
  assert.match(labels(old), /OLD SOLVE/);
  for (const text of [statusChips(old)[0].tip, staleText(old, false), staleText(old, true), staleText(old, false, 'BTN')]) {
    assert.match(text, /worth/);
    assert.doesNotMatch(text, /lock/i);
  }
  assert.match(staleText(old, false, 'BTN'), /updates BTN alone/);
  assert.equal(staleText({ ...old, locks_moved:false }, false), '');
});

test('API guards every mutation, including empty-body history commands and a root freeze', async t => {
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, opts) => {
    requests.push([opts.method, url, opts.body && JSON.parse(opts.body)]);
    return { ok:true, json:async () => ({}) };
  });
  const expected = 'game.3';
  const base = '/api/preflop/';
  const body = lockRequest(path, [70,20,10], new Set(), 'least_loss');
  assert.throws(() => api.pfLock(body), /Refresh/);
  assert.throws(() => api.pfLocksClear(), /Refresh/);
  await api.pfLocks();
  await api.pfLock(body, expected);
  await api.pfLock({ path:[] }, expected);
  await api.pfUnlock(path, expected);
  await api.pfLockUndo(expected);
  await api.pfLockRedo(expected);
  await api.pfLocksClear(expected);
  await api.pfBuild({}, 'coupled_deck_v1', expected);
  await api.pfSolve({ expected });
  await api.pfLoadGame('test', expected);
  await api.pfSaveGame('test', expected);
  await api.pfTable([{},{}], expected);
  await api.pfHero(1, expected);
  await api.pfTrust(0, expected);
  await api.pfStop(expected);
  const post = (name, data) => ['POST', base + name + '?expected=game.3', data];
  assert.deepEqual(requests, [
    ['GET', base+'locks', undefined],
    post('lock', body), post('lock', { path:[] }), post('unlock', { path }),
    post('locks/undo'), post('locks/redo'), post('locks/clear'),
    ['POST', base+'spot?multiway_model=coupled_deck_v1&expected=game.3', {}],
    ['POST', base+'solve', { expected }],
    ['POST', base+'load', { name:'test', expected }],
    ['POST', base+'save', { name:'test', expected }],
    ['POST', base+'table', { seats:[{},{}], expected }],
    ['POST', base+'hero', { seat:1, expected }],
    ['POST', base+'trust', { trust:0, expected }],
    post('stop'),
  ]);
});

// Fire the real handlers, including a detached button whose click arrives late.
function tree(t, width = 1400) {
  const doc = document, tab = new El('section');
  tab.clientWidth = width; // room for the box beside the chart
  tab.className = 'active';
  tab.id = 'view-preflop';
  document.body.replaceChildren(tab);
  const ctx = { level:43, running:false, blocked:false, path:[...path], seat:(_,p) => p };
  const grid = new El(), panel = new El(), open = new El('button'), bar = new El(), stale = new El();
  tab.append(grid, panel, open, bar, stale);
  for (const root of [panel, bar]) {
    root.button = label => {
      const match = root.querySelectorAll('button').find(b => b.textContent === label);
      assert.ok(match, label + ' missing from ' + root.textContent);
      return match;
    };
  }
  const cells = Array.from({ length:169 }, () => new El());
  cells.forEach(n => n.className = 'cell');
  grid.append(...cells);
  const calls = [], errors = [];
  const sent = name => async (...args) => {
    calls.push([name,...args]);
    return { changed:true, locks:[lock], lock_state:{...stamp, revision:4, locks_moved:true, can_undo:true} };
  };
  const actions = {
    pfLock:sent('set'), pfUnlock:sent('remove'), pfLockUndo:sent('undo'),
    pfLockRedo:sent('redo'), pfLocksClear:sent('clear'),
  };
  const box = createPreflopLocks({
    els: { grid, locks:bar, lockPanel:panel, lockOpen:open, stale }, cells, api:actions,
    context:() => ctx, onEdit:() => {}, toast:m => errors.push(m),
    go:p => calls.push(['jump',p]), solve:s => calls.push(['solve',s]),
  });
  const keys = doc.on.keydown.at(-1);
  t.after(() => doc.removeEventListener('keydown', keys));
  const draw = (view = bb(), locks = []) => box.show(view, ctx.path,
    [{ kind:'action', actions:acts }], ['blue','green','red'], { locks, lock_state:view?.publication });
  box.reset({ lock_state:stamp });
  draw();
  const pick = i => grid.fire('click',{ target:cells[i], detail:1 });
  return { doc, tab, ctx, grid, cells, bar, stale, panel, open, actions, calls, errors, box, draw, pick };
}

test('click, arrow keys and Space pick suited and offsuit hands, Esc clears', t => {
  const { cells, grid, doc, pick, panel, calls } = tree(t);
  assert.equal(cells.filter(c => c.tabIndex === 0).length, 1);
  pick(0);
  assert.equal(cells[0].attrs['aria-pressed'], 'true');
  pick(0);
  assert.equal(cells[0].attrs['aria-pressed'], 'false');
  pick(0);
  // After a click there is no ring, and the arrows left and right go along the line (line_keys.js).
  cells[0].focus();
  let taken = false;
  const arrow = (cell, key) => grid.fire('keydown',{ target:cell, key, preventDefault() { taken = true; } });
  arrow(cells[0],'ArrowRight');
  assert.ok(doc.activeElement === cells[0] && !taken);
  assert.ok(!grid.classList.contains('keys'));
  // With the keyboard on the chart they move from hand to hand.
  grid.fire('keyup',{ target:cells[0], key:'Tab' });
  arrow(cells[0],'ArrowRight');
  assert.ok(doc.activeElement === cells[1] && taken);
  arrow(cells[13],'ArrowLeft');
  assert.ok(doc.activeElement === cells[13]);
  grid.fire('pointerdown',{ target:cells[0] });
  assert.ok(!grid.classList.contains('keys'));
  arrow(cells[0],'ArrowDown');
  assert.ok(doc.activeElement === cells[13] && grid.classList.contains('keys'));
  grid.fire('pointercancel');
  grid.fire('keydown',{ target:cells[1], key:' ' });
  grid.fire('keydown',{ target:cells[13], key:'Enter' });
  assert.match(panel.textContent,/AA, AKs, AKo/);
  assert.match(panel.textContent,/22 combos/);
  doc.fire('keydown',{ key:'Escape' });
  assert.equal(cells.filter(c => c.classList.contains('picked')).length,0);
  assert.ok(panel.button('LOCK RANGE'));
  pick(168);
  assert.match(panel.textContent,/22 here/);
  panel.button('whole range').fire('click');
  pick(0);
  pick(13);
  panel.querySelector('.lk-always').fire('click');
  panel.button('LOCK 2 HANDS').fire('click');
  assert.deepEqual(calls, [['set',{path,target:{method:'hands', hands:[168,155], freqs:[0,0,1]}},'game.3']]);
});

test('the box is closed where it has no room, keeps the choice, and never opens under a click', t => {
  const sizes = [];
  t.mock.property(globalThis, 'ResizeObserver', class { constructor(f) { sizes.push(f); } observe() {} });
  t.after(() => localStorage.clear());
  const isOpen = ({ open, panel }) => {
    const shown = !panel.classList.contains('hidden');
    assert.equal(open.attrs['aria-expanded'], String(shown)); // the button says what the box does
    return shown;
  };
  const narrow = tree(t, 900);
  const resize = width => { narrow.tab.clientWidth = width; sizes[0](); };
  assert.ok(!isOpen(narrow));
  narrow.pick(0);
  narrow.pick(1);
  assert.ok(!isOpen(narrow));
  assert.match(narrow.open.textContent, /2 hands picked/);
  assert.ok(narrow.box.unfold()); // sent there by "How to study this line"
  assert.ok(isOpen(narrow));
  assert.ok(narrow.panel.button('LOCK 2 HANDS'));
  assert.doesNotMatch(narrow.open.textContent, /picked/); // the box says it now
  resize(900); // only the height changed: it stays open
  assert.ok(isOpen(narrow));
  resize(1400);
  resize(0); // another tab is showing
  assert.ok(isOpen(narrow));
  resize(900);
  assert.ok(!isOpen(narrow));
  assert.equal(localStorage.getItem('gtopen.pflLockOpen'), null);

  const wide = tree(t);
  assert.ok(isOpen(wide));
  wide.open.fire('click');
  assert.ok(!isOpen(wide));
  assert.ok(!isOpen(tree(t))); // remembered for the next visit
  wide.open.fire('click');
  assert.ok(isOpen(tree(t, 900)));

  wide.draw({ ...bb(), kind:'fold_win' }); // no decision, nothing to lock
  assert.ok(wide.open.classList.contains('hidden') && wide.panel.classList.contains('hidden'));
  assert.equal(wide.box.unfold(), false);
});

test('RE-SOLVE is amber only while the numbers are out of date', t => {
  const { box, panel, open, stale, draw } = tree(t);
  t.after(() => localStorage.clear());
  assert.ok(!panel.button('RE-SOLVE').classList.contains('due'));
  const moved = { ...stamp, revision:4, locks_moved:true };
  box.sync(moved);
  draw({ ...bb(), publication:moved }, [lock]);
  assert.ok(panel.button('RE-SOLVE').classList.contains('due'));
  assert.equal(stale.querySelector('.btn'), null);
  open.fire('click'); // closed, it stands beside OLD SOLVE instead
  assert.equal(stale.querySelector('.btn').textContent, 'RE-SOLVE');
  open.fire('click');
  assert.equal(stale.querySelector('.btn'), null);
});

test('editor handles typed mixes in reverse display order and ignores double clicks', t => {
  const { panel, calls, box } = tree(t);
  const fields = panel.querySelectorAll('input');
  assert.deepEqual(fields.map(n => n.value),['10','41','49']);
  fields[1].value = '20';
  fields[1].fire('input');
  assert.equal(panel.button('LOCK RANGE').disabled,true);
  panel.button('as played now').fire('click');
  assert.equal(fields[1].value,'41');
  fields[1].value = '20';
  fields[2].value = '70';
  fields[2].fire('input');
  panel.button('Scale').fire('click');
  const go = panel.button('LOCK RANGE');
  assert.equal(go.disabled,false);
  go.fire('click');
  go.fire('click'); // a double click has only one effect
  assert.deepEqual(calls, [['set',{path,target:{method:'scale', freqs:[.7,.2,.1]}},'game.3']]);
  assert.ok(box.busy);
});

test('old, running, canonical, unsolved and terminal views never edit the solver', t => {
  const { box, ctx, draw, panel, calls, cells, pick } = tree(t);
  const freeze = panel.button('Freeze');
  ctx.level = 42;
  draw();
  assert.ok(panel.classList.contains('hidden'));
  ctx.level = 43;
  for (const v of [
    { ...bb(), publication:undefined }, { ...bb(), publication:{...stamp,session_id:'other'} },
    { ...bb(), publication:{...stamp,revision:1} }, { ...bb(), strategy_note:'Not solved' },
    { kind:'pot_share', publication:stamp },
  ]) {
    draw(v);
    assert.ok(panel.classList.contains('hidden'));
    pick(0);
    assert.ok(!cells[0].classList.contains('picked'));
  }
  ctx.blocked = true;
  draw();
  assert.ok(panel.classList.contains('hidden'));
  ctx.blocked = false;
  ctx.running = true;
  draw();
  assert.match(panel.textContent,/STOP/);
  freeze.fire('click');
  assert.deepEqual(calls,[]);
});

test('buttons and a held pointer cannot apply to the next view, even on a round trip', t => {
  const { ctx, panel, calls, box, draw, grid, pick, cells } = tree(t);
  const freeze = panel.button('Freeze'), submit = panel.button('LOCK RANGE'), solve = panel.button('RE-SOLVE');
  ctx.path = [];
  freeze.fire('click');
  ctx.path = path;
  box.suspend();
  pick(1);
  solve.fire('click');
  draw();
  assert.ok(!cells[1].classList.contains('picked'));
  grid.fire('pointerdown');
  box.suspend();
  draw();
  pick(0);
  assert.ok(!cells[0].classList.contains('picked'));
  freeze.fire('click');
  submit.fire('click');
  solve.fire('click');
  const later = panel.button('Freeze');
  box.reset({ lock_state:{...stamp,session_id:'replaced'} });
  later.fire('click');
  assert.deepEqual(calls,[]);
  box.reset({ lock_state:stamp });
  draw();
  panel.button('Freeze').fire('click');
  assert.deepEqual(calls,[['set',{path},'game.3']]);
});

test('a later status protects new locks before the list or chart has arrived', t => {
  const { box, panel, calls, draw } = tree(t);
  const old = panel.button('Freeze');
  assert.equal(box.count, 0);
  const next = {...stamp, revision:4, lock_count:2};
  box.sync(next);
  assert.equal(box.stamp, 'game.4');
  assert.match(discardMessage('Building', {count:box.count}), /2 current node locks/);
  old.fire('click');
  box.sync({...stamp, lock_count:0});
  assert.equal(box.count, 2);
  assert.deepEqual(calls, []);
  draw({...bb(),publication:next},[lock,{...lock,path:[]}]);
  assert.ok(box.isLocked(path));
  assert.ok(box.isLocked([]));
  assert.ok(!box.isLocked([0]));
});

test('the chip keeps fractional targets and distinguishes a cold call from the raise', t => {
  const { draw, bar } = tree(t);
  const call = { actor:4,actor_pos:'SB',kind:'call',label:'Call 2.5',to:2.5 };
  const multiway = { ...lock,line:[...lock.line,call],hands:[168],hand_freqs:[.702,.195,.103] };
  draw(bb(),[multiway]);
  assert.match(bar.textContent,/BB vs BTN 2.5 bb \+ SB · AA · 70.2% Fold, 19.5% Call, 10.3% 3-bet 7.5 bb/);
  draw(bb(),[{...lock,line:[{...call,to:1,label:'Call 1'}]}]);
  assert.match(bar.textContent,/BB vs SB · unraised/);
});

test('chips, stale banner and strip differences follow the edit through re-solve', async t => {
  const { box, panel, bar, ctx, stale, cells, calls, draw } = tree(t);
  panel.button('LOCK RANGE').fire('click');
  await Promise.resolve();
  const moved = { ...stamp, revision:4, locks_moved:true, can_undo:true };
  draw({...bb(),publication:moved},[{...lock,hands:[168],hand_freqs:[.7,.2,.1]}]);
  assert.match(bar.textContent,/BB vs BTN 2.5 bb.*AA · 70% Fold/);
  assert.match(bar.querySelector('.lb-go').dataset.tip,/Whole range here: 49% Fold/);
  draw({...bb(),publication:moved},[{...lock,hands:[167,168]}]);
  assert.match(bar.textContent,/AA, AKs · different mixes/);
  assert.ok(cells[0].classList.contains('pfl-hand-locked'));
  assert.match(stale.textContent,/^OLD SOLVE$/); // the box is open and has RE-SOLVE
  assert.match(stale.querySelector('.pfl-state').dataset.tip,/before your last lock change/);
  bar.querySelector('.lb-go').fire('click');
  assert.deepEqual(calls.at(-1),['jump',path]);
  const freq = new El();
  box.compare(freq, [], 0, {freq:.7});
  assert.equal(freq.textContent,'');
  panel.button('RE-SOLVE').fire('click');
  assert.deepEqual(calls.at(-1),['solve','game.4']);
  const solving = {...moved,revision:5};
  ctx.running = true;
  box.sync(solving);
  draw({...bb(),publication:solving},[lock]);
  assert.match(stale.textContent,/RE-SOLVING/);
  assert.equal(bar.querySelector('.lb-x').disabled,true);
  assert.equal(bar.button('undo').disabled,true);
  ctx.running = false;
  draw({...bb(),publication:{...solving,locks_moved:false}},[lock]);
  assert.ok(stale.classList.contains('hidden'));
  box.compare(freq, [0], 0, {freq:.7});
  assert.equal(freq.textContent,''); // an unvisited branch has no comparison
  box.compare(freq, [], 0, {freq:.7});
  assert.equal(freq.textContent,'49% → 70%');
  bar.querySelector('.lb-x').fire('click');
  assert.deepEqual(calls.at(-1),['remove',path,'game.5']);
});

test('shortcut scope leaves text editing, hidden tabs and unavailable history alone', t => {
  const { doc, tab, draw, calls } = tree(t);
  const keys = { key:'z', ctrlKey:true };
  doc.fire('keydown',keys);
  draw({ ...bb(), publication:{...stamp, can_undo:true, can_redo:true} },[lock]);
  doc.fire('keydown',{...keys,target:new El('input')});
  const manager = new El('dialog'), close = new El('button');
  manager.append(close);
  tab.append(manager);
  for (const key of ['z', 'y']) doc.fire('keydown',{...keys, key, target:close});
  tab.classList.remove('active');
  doc.fire('keydown',keys);
  tab.classList.add('active');
  assert.deepEqual(calls,[]);
  let prevented = false;
  // (with Russian letters on, too)
  doc.fire('keydown',{...keys,key:'я',code:'KeyZ',shiftKey:true, preventDefault() { prevented = true; }});
  assert.ok(prevented);
  assert.deepEqual(calls,[['redo','game.3']]);
});

test('server text is displayed literally and rejected edits release the busy state', async t => {
  const { panel, bar, draw, actions, errors, box } = tree(t);
  const untrusted = '<img src=x onerror=alert(1)>';
  const labels = acts.map(a => ({...a, label:untrusted}));
  draw({...bb(),actor_pos:untrusted,actions:labels},[{...lock,actor_pos:untrusted,actions:labels}]);
  for (const n of [panel,bar]) assert.ok(n.textContent.includes(untrusted));
  assert.equal(document.querySelector('img'),null);
  actions.pfLock = async () => { throw new Error('409 — refresh the tree'); };
  panel.button('LOCK RANGE').fire('click');
  await Promise.resolve();
  assert.deepEqual(errors,['409 — refresh the tree']);
  assert.ok(!box.busy);
});

test('RNR names the adapting opponents, disables Least EV loss and sends Scale', t => {
  const { ctx, panel, stale, calls, draw } = tree(t);
  ctx.hero = 'BTN';
  const moved = { ...stamp, locks_moved:true, rnr_active:true };
  draw({...bb(),publication:moved},[lock]);
  assert.match(stale.querySelector('.pfl-state').dataset.tip, /HERO and the adapting opponents/);
  assert.doesNotMatch(stale.querySelector('.pfl-state').dataset.tip, /Only BTN/);
  assert.match(panel.textContent, /unavailable with Trust the read/);
  assert.ok(panel.button('Least EV loss').disabled);
  assert.equal(panel.button('Scale').attrs['aria-pressed'], 'true');
  panel.button('Least EV loss').fire('click');
  panel.button('LOCK RANGE').fire('click');
  assert.equal(calls[0][1].target.method, 'scale');
});

async function lab(t, intercept = () => {}) {
  const web = name => readFileSync(new URL('../web/' + name, import.meta.url), 'utf8');
  document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
  const app = web('js/app.js'), from = app.indexOf('initPreflopLab({');
  const els = Object.fromEntries([...app.slice(from, app.indexOf('toast,',from))
    .matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
  els.lockPanel.parentElement.clientWidth = 1400;
  const { initPreflopLab } = await import('../web/js/preflop_lab.js');
  const config = { positions:['SB','BB'], posts:[.5,1], stack:25, open_raises:[2.5],
    raise_mults:[3], max_raises:2, limp:false, add_allin:false, realization:'balanced' };
  const prompts = [], errors = [], writes = [];
  const game = {
    yes:false, iteration:70, hero:null, seats:[{},{}],
    meta:{...stamp, can_undo:true, locks_moved:true, lock_count:1},
    locks:[{...lock,actor:0,actor_pos:'SB',path:[],line:[]}],
  };
  const session = () => ({config, seats:game.seats, state:'done', iteration:game.iteration,
    hero:game.hero, locks:game.locks, lock_state:game.meta});
  t.mock.method(globalThis,'confirm',text => { prompts.push(text); return game.yes; });
  t.mock.method(globalThis,'fetch',async (url, opts) => {
    const route = url.split('?')[0].split('/').at(-1);
    const data = opts.body ? JSON.parse(opts.body) : {};
    const ok = data => reply(200,data);
    if (opts.method === 'POST' && !['estimate','node'].includes(route)) writes.push([route,data,url]);
    const override = await intercept({ route, url, data, game, ok, session });
    if (override) return override;
    const {meta, locks} = game;
    if (url === '/api/version') return ok({server_level:43});
    if (route === 'session') return ok(session());
    if (route === 'status') return ok({...meta,state:'done',hero:game.hero,iteration:game.iteration,
      published_iteration:game.iteration,...game.status});
    if (route === 'locks') return ok({locks,lock_state:meta});
    if (route === 'estimate') return ok({ok:true,nodes:101,mem_bytes:1e6});
    if (route === 'capabilities') return ok({});
    if (['archetypes','profiles','saves','scenarios'].includes(route)) return ok([]);
    if (route === 'node') {
      if (game.failNode) return reply(503, 'temporarily unavailable');
      if (data.path.length && game.delay) await new Promise(resolve => { game.release = resolve; });
      const step = i => ({kind:'action',actor:i,actor_pos:config.positions[i],chosen:data.path[i] ?? null,
        pot:1.5, actions:[{kind:'fold',label:'Fold',freq:.6}, {kind:'raise',label:'Raise 2.5',to:2.5,freq:.4}]});
      const v = step(data.path.length);
      return ok({...v,positions:config.positions, live:[true,true],invested:[.5,1],reach_prob:1,
        reach:Array(169).fill(1),strategy:v.actions.flatMap(a => Array(169).fill(a.freq)),publication:meta,
        history:config.positions.slice(0,data.path.length+1).map((_,i) => step(i))});
    }
    if (route === 'solve') {
      game.meta = {...meta,revision:meta.revision + 1,locks_moved:false};
      return ok({ok:true});
    }
    if (route === 'load') {
      game.locks = [];
      game.meta = {...stamp,session_id:'new',revision:0,lock_count:0};
      return ok(session());
    }
    return reply(404,{});
  });
  const page = initPreflopLab({ els, onExport() {}, onExport3() {}, gotoSetup() {},
    toast: (text,bad) => { if (bad) errors.push(text); } });
  const button = name => els.lockPanel.querySelectorAll('button').find(n => n.textContent === name);
  const adopted = () => until('adopted root',() => button('LOCK RANGE') && !els.lockPanel.inert);
  const load = async () => { els.savedSel.value = 'baseline'; await els.savedSel.fire('change'); await els.loadGame.click(); };
  return {game, page, els, prompts, errors, writes, button, adopted, load};
}

// Exercise the page wiring too. Delay a real navigation between the click
// on the strip and the arrival of the new matrix, then replace the session.
test('Preflop Lab guards a pending node, rebuild, load and a staged stack change', async t => {
  const {game, els, prompts, errors, writes, button, adopted, load} = await lab(t);
  game.delay = true;
  await adopted();
  assert.match(els.stale.textContent,/OLD SOLVE/);
  const old = button('LOCK RANGE');
  await els.ribbon.querySelectorAll('.hist-chip')[1].click();
  await until('node request',() => !!game.release);
  assert.ok(els.lockPanel.inert);
  await old.click();
  await els.grid.querySelector('.cell').click();
  assert.deepEqual(writes,[]);
  game.delay = false;
  game.release();
  await until('BB answer',() => els.lockPanel.textContent.includes('BB plays') && !els.lockPanel.inert);
  assert.ok(!els.grid.querySelector('.picked'));
  await old.click();
  await els.build.click();
  await load();
  assert.match(prompts[0],/Building.*node lock/);
  assert.match(prompts[1],/Loading.*node lock/);
  assert.deepEqual(writes,[]);
  els.stack.value = '70';
  await button('RE-SOLVE').click();
  await until('solve accepted',() => els.stale.classList.contains('hidden') && !els.lockPanel.inert);
  assert.deepEqual(writes.map(r => r[0]),['solve']);
  assert.equal(writes[0][1].expected,'game.3');
  const removed = els.locks.querySelector('.lb-x');
  game.yes = true;
  await load();
  await until('new session',() => els.locks.classList.contains('hidden') && button('Freeze') && !els.lockPanel.inert);
  await removed.click();
  await old.click();
  await wait(10);
  assert.deepEqual(writes[1].slice(0,2),['load',{name:'baseline',expected:'game.4'}]);
  assert.equal(writes.length,2);
  assert.deepEqual(errors,[]);

  game.failNode = true;
  const freeze = button('Freeze');
  await els.ribbon.querySelectorAll('.hist-chip')[1].click();
  await until('retry after a network error',() => els.nodeTitle.querySelector('button'));
  await freeze.click();
  assert.equal(writes.length,2);
  assert.match(errors[0],/temporarily unavailable/);
  game.failNode = false;
  await els.nodeTitle.querySelector('button').click();
  await until('retry reached the right seat',() => !els.lockPanel.inert && els.lockPanel.textContent.includes('BB plays'));
  assert.equal(errors.length,1);
});

for (const action of ['spot', 'load']) {
  test(action + ' rechecks an unknown session and confirms the recovered revision', async t => {
    let reads = 0, versions = 0;
    const {game, els, writes, prompts, errors, load} = await lab(t, ({route,ok}) => {
      if (route === 'version' && !versions++) throw new Error('offline');
      if (route === 'session' && ++reads <= 2) throw new Error('offline');
      if (route === 'spot') return ok({nodes:2,lock_state:{...stamp,session_id:'new',lock_count:0}});
    });
    const replace = action === 'spot' ? () => els.build.click() : load;
    await replace();
    assert.equal(reads, 2);
    assert.match(errors[0], /Cannot verify/);
    assert.deepEqual(writes, []);
    await replace();
    assert.match(prompts[0], /current node lock/);
    assert.deepEqual(writes, []);
    game.yes = true;
    await replace();
    assert.equal(writes.length, 1);
    const [route, data, url] = writes[0];
    assert.equal(route, action);
    assert.equal(data.expected ?? new URL(url, 'http://localhost').searchParams.get('expected'), 'game.3');
    await wait(20);
  });
}

test('an explicit empty session allows the first LOAD with an empty guard', async t => {
  const {load, writes, prompts} = await lab(t, ({route}) => {
    if (route === 'session') return {ok:false,status:400,text:async () => 'no preflop game built yet'};
  });
  await load();
  assert.equal(writes[0][1].expected,'empty');
  assert.deepEqual(prompts, []);
  await wait(20);
});

function savePrompt(t) {
  globalThis.prompt = () => 'OLD_TABLE';
  t.after(() => { delete globalThis.prompt; });
}

test('a late saves list cannot save the newly loaded game under the old name', async t => {
  savePrompt(t);
  let hold = false, release;
  const {game, els, writes, errors, adopted, load} = await lab(t, async ({route}) => {
    if (route === 'saves' && hold) await new Promise(resolve => { release = resolve; });
  });
  await adopted();
  hold = true;
  const saving = els.saveGame.click();
  await until('SAVE waits for names', () => !!release);
  game.yes = true;
  await load();
  await adopted();
  release();
  await saving;
  assert.deepEqual(writes.map(r => r[0]), ['load']);
  assert.match(errors.at(-1), /Save canceled/);
});

test('a lost unlock reply invalidates saved at the next revision even with zero locks', async t => {
  savePrompt(t);
  const {els, prompts, writes, adopted} = await lab(t, ({route,game,ok}) => {
    if (route === 'save') return ok({iteration:70});
    if (route === 'unlock') {
      game.meta = {...game.meta, revision:4, lock_count:0, locks_moved:true};
      game.locks = [];
      throw new Error('reply lost');
    }
  });
  await adopted();
  const chip = document.getElementById('pfl-save-state');
  await els.saveGame.click();
  assert.match(chip.textContent,/\bsaved\b/);
  await els.locks.querySelector('.lb-x').click();
  await until('new unsaved revision', () => /unsaved/.test(chip.textContent) && !els.locks.querySelector('.lb-x'));
  assert.match(els.stale.textContent, /OLD SOLVE/);
  await els.build.click();
  assert.match(prompts.at(-1), /discard the unsaved solve/);
  assert.deepEqual(writes.map(r => r[0]), ['save','unlock']);
});

test('a replaced session disables table, HERO, Trust and STOP including detached handlers', async t => {
  const {game, page, els, writes, adopted} = await lab(t, ({game, route}) => {
    if (route === 'session') {
      game.hero = 0;
      game.status = {trust:0.5,trust_seats:[1]};
    }
  });
  await adopted();
  await until('trust control', () => els.trust.querySelector('input'));
  const slider = els.trust.querySelector('input');
  els.hero.value = '1';
  await els.hero.fire('change');
  assert.ok(!els.applyBtn.disabled);
  game.meta = {...game.meta,session_id:'replaced'};
  await page.refresh();
  assert.match(els.nodeTitle.textContent, /Another game/);
  assert.ok(els.modelBox.inert && els.applyBtn.disabled && els.hero.disabled && els.stop.disabled);
  await slider.fire('change');
  await els.applyBtn.fire('click');
  await els.stop.fire('click');
  await els.solve.fire('click');
  assert.deepEqual(writes, []);
});

// GTOpen was stopped and started while the page stayed open: no game there.
for (const restarted of [true, false]) {
  test(`SOLVE builds the form again after ${restarted ? 'a restart' : 'another tab replaced the game'}`, async t => {
    let lost = false;
    const gone = { ok:false, status:400, headers:{ get:() => 'text/plain' }, text:async () => 'no preflop game built yet' };
    const {game, page, els, errors, writes, adopted} = await lab(t, ({route, game, ok}) => {
      if (route === 'spot') {
        lost = false;
        game.locks = [];
        game.meta = {...stamp,session_id:'rebuilt',revision:0,lock_count:0};
        return ok({ok:true,...game.meta});
      }
      if (!lost || !restarted) return undefined;
      if (route === 'status') return ok({session_id:'fresh',revision:0,iteration:0,published_iteration:0});
      return ['version','estimate','capabilities','archetypes','profiles','saves','scenarios'].includes(route) ? undefined : gone;
    });
    await adopted();
    lost = true;
    if (!restarted) game.meta = {...game.meta,session_id:'replaced'};
    await page.refresh();
    assert.match(els.nodeTitle.textContent, restarted ? /GTOpen was restarted/ : /Another game is open/);
    assert.ok(els.modelBox.inert && els.saveGame.disabled);
    assert.ok(!els.solve.disabled && !els.savedSel.disabled);
    game.yes = true;
    await els.solve.fire('click');
    await until('built and solving', () => writes.some(w => w[0] === 'solve'));
    assert.deepEqual(writes.map(w => w[0]).filter(w => w !== 'table'), ['spot','solve']);
    await until('page is live again', () => !els.modelBox.inert);
    assert.deepEqual(errors, []);
  });
}

test('after model reset the old list cannot clear a new lock at iteration zero', async t => {
  let release;
  const {els, writes, adopted} = await lab(t, async ({game,route,ok,data}) => {
    if (route === 'hero') {
      game.hero = data.seat;
      game.iteration = 0;
      game.meta = {...game.meta, revision:4};
      game.locks = [{...lock, actor:1, actor_pos:'BB', path:[1]}];
      return ok({ok:true,lock_state:game.meta});
    }
    if (route === 'locks' && game.iteration === 0) await new Promise(resolve => { release = resolve; });
    if (route === 'clear') {
      game.meta = {...game.meta,revision:5,lock_count:0};
      game.locks = [];
      return ok({changed:true,locks:[],lock_state:game.meta});
    }
  });
  await adopted();
  const clear = () => els.locks.querySelectorAll('button').find(b => b.textContent === 'clear all');
  const old = clear();
  assert.match(els.locks.textContent, /SB first in/);
  els.hero.value = '1';
  await els.hero.fire('change');
  await els.applyBtn.click();
  await until('list for reset revision', () => !!release);
  await old.click();
  assert.ok(els.locks.inert);
  assert.deepEqual(writes.map(r => r[0]), ['hero']);
  assert.equal(writes[0][1].expected, 'game.3');
  release();
  await until('current list at iteration zero', () => !els.locks.inert && /BB vs/.test(els.locks.textContent));
  assert.doesNotMatch(els.locks.textContent, /SB first in/);
  await old.click();
  assert.equal(writes.length, 1);
  await clear().click();
  assert.match(writes[1][2], /clear\?expected=game\.4$/);
  await until('cleared', () => !els.locks.querySelector('.lb-x'));
});

const httpError = (status, detail) => ({ok:false, status, text:async () => detail});
async function pickSeat(els, i, value) {
  const select = els.modelBox.querySelectorAll('select')[i];
  select.value = value;
  await select.fire('change');
}
function acceptTable({game, data, ok}) {
  game.seats = data.seats;
  game.meta = {...game.meta, revision:game.meta.revision+1};
  return ok({hero:game.hero, lock_state:game.meta});
}

test('after a 409 the next table write keeps the BB freeze from the accepted revision', async t => {
  const {els, writes, button, adopted} = await lab(t, request => {
    const {route, game} = request;
    if (route === 'session') { game.locks = []; game.meta.lock_count = 0; }
    if (route === 'lock') {
      game.seats = [{}, {frozen:true}];
      game.status = {frozen:[false,true]};
      game.meta = {...game.meta, revision:5};
      return httpError(409, 'The preflop game changed.');
    }
    if (route === 'table') return acceptTable(request);
  });
  await adopted();
  await button('Freeze').click();
  await adopted();
  await pickSeat(els, 0, 'frozen');
  await els.applyBtn.click();
  assert.deepEqual(writes.map(r => r[0]), ['lock','table']);
  assert.equal(writes[1][1].expected, 'game.5');
  assert.deepEqual(writes[1][1].seats.map(s => s.frozen), [true,true]);
  await adopted();
});

test('a late session cannot pair its old profile with a newer revision or lose a staged SB', async t => {
  const profile = {name:'Caller', buckets:[], postflop:{cbet:[30,40,50]}};
  let release;
  const {els, button, writes, adopted} = await lab(t, async request => {
    const {route, game, ok, session} = request;
    if (route === 'session') { game.locks = []; game.meta.lock_count = 0; }
    if (route === 'lock') {
      game.meta = {...game.meta,revision:5};
      return httpError(409, 'The preflop game changed.');
    }
    if (route === 'session' && game.meta.revision === 5) {
      const old = {...session(), lock_state:{...game.meta,revision:4}};
      await new Promise(resolve => { release = resolve; });
      game.seats = [{}, {profile}];
      game.meta = {...game.meta,revision:6};
      return ok(old);
    }
    if (route === 'table') return acceptTable(request);
  });
  await adopted();
  await pickSeat(els, 0, 'frozen');
  await button('Freeze').click();
  await until('reading seats', () => !!release);
  await els.applyBtn.fire('click');
  assert.deepEqual(writes.map(r => r[0]), ['lock']);
  release();
  await until('current BB', () => els.modelBox.querySelectorAll('select')[1].value === 'saved:Caller');
  assert.match(els.applyBtn.textContent, /1 unapplied/);
  await els.applyBtn.click();
  assert.equal(writes[1][1].expected, 'game.6');
  assert.deepEqual(writes[1][1].seats, [{frozen:true,profile:null},{frozen:false,profile}]);
  await adopted();
});

test('an edit during APPLY stays staged and the next SOLVE sends it first', async t => {
  let release;
  const {els, writes, adopted} = await lab(t, async request => {
    if (request.route !== 'table') return;
    if (!release) await new Promise(resolve => { release = resolve; });
    return acceptTable(request);
  });
  await adopted();
  await pickSeat(els, 0, 'frozen');
  const applying = els.applyBtn.click();
  await until('pending table', () => !!release);
  await pickSeat(els, 0, 'live');
  release();
  await applying;
  assert.match(els.applyBtn.textContent, /1 unapplied/);
  assert.equal(els.applyBtn.disabled, false);
  await els.solve.click();
  assert.deepEqual(writes.map(([route,data]) => [route,data.expected,data.seats?.[0].frozen]),
    [['table','game.3',true],['table','game.4',false],['solve','game.5',undefined]]);
  await adopted();
});

test('SOLVE pauses if another seat changes while its table request is in flight', async t => {
  let release;
  const {els, writes, errors, adopted} = await lab(t, async request => {
    if (request.route !== 'table') return;
    await new Promise(resolve => { release = resolve; });
    return acceptTable(request);
  });
  await adopted();
  await pickSeat(els, 0, 'frozen');
  const solving = els.solve.click();
  await until('SOLVE applying seats', () => !!release);
  await pickSeat(els, 1, 'frozen');
  release();
  await solving;
  await adopted();
  assert.deepEqual(writes.map(r => r[0]), ['table']);
  assert.deepEqual(writes[0][1].seats.map(s => s.frozen), [true,false]);
  assert.match(els.applyBtn.textContent, /1 unapplied/);
  assert.match(errors.at(-1), /changed during APPLY/);
});

test('when both tabs edit BB, declining replacement preserves the server profile and local draft', async t => {
  const {els, writes, prompts, adopted} = await lab(t, request => {
    const {game,route} = request;
    if (route === 'unlock') {
      game.meta = {...game.meta,revision:4};
      game.seats[1] = {profile:{name:'Caller', buckets:[]}};
      return httpError(409, 'The preflop game changed.');
    }
    if (route === 'table') return acceptTable(request);
  });
  await adopted();
  await pickSeat(els, 1, 'frozen');
  await els.locks.querySelector('.lb-x').click();
  await adopted();
  await els.applyBtn.click();
  assert.match(prompts.at(-1), /BB changed in another tab/);
  assert.deepEqual(writes.map(r => r[0]), ['unlock']);
  assert.equal(els.modelBox.querySelectorAll('select')[1].value, 'frozen');
  assert.match(els.applyBtn.textContent, /1 unapplied/);
});

test('the HERO mask and an explicit freeze are distinct on a resumed table', async t => {
  const {els, adopted} = await lab(t, ({route, game, ok, session}) => {
    if (route === 'session') {
      game.hero = 0;
      game.seats = [{}, {frozen:true}];
      return ok({...session(), table_frozen:[false,true]});
    }
  });
  await adopted();
  assert.equal(els.hero.value, '0');
  assert.equal(els.modelBox.querySelectorAll('select')[1].value, 'frozen');
  assert.equal(els.applyBtn.disabled, true);
});

test('a frozen HERO rejection stays visible and does not start a solve without HERO', async t => {
  const {els, writes, errors, adopted} = await lab(t, ({route, game}) => {
    if (route === 'session') game.seats = [{frozen:true},{}];
    if (route === 'hero') return httpError(400, 'seat SB is frozen — unfreeze it before making it hero');
  });
  await adopted();
  els.hero.value = '0';
  await els.hero.fire('change');
  await els.solve.click();
  assert.deepEqual(writes.map(r => r[0]), ['hero']);
  assert.match(errors.at(-1), /SB is frozen/);
  assert.match(els.applyBtn.textContent, /1 unapplied/);
  assert.equal(els.hero.value, '0');
  await wait(20);
});

test('a solve finished at the first poll completes and retries only a genuinely deferred HERO', async t => {
  let attempts = 0;
  const {els, writes, errors} = await lab(t, ({route, game, ok, data}) => {
    if (route === 'session') game.iteration = 0;
    if (route === 'solve') game.iteration = 10;
    if (route === 'hero') {
      if (++attempts === 1) return httpError(400, 'solve the table first — hero mode freezes the other seats at their CURRENT strategies, which are uniform random before a solve');
      game.hero = data.seat;
      game.meta = {...game.meta,revision:5};
      game.iteration = 0;
      return ok({lock_state:game.meta});
    }
  });
  await until('unsolved table', () => els.buildInfo.textContent === 'session resumed');
  els.hero.value = '1';
  await els.hero.fire('change');
  await els.solve.click();
  await until('first poll reports done', () => /^done/.test(els.prog.querySelector('span').textContent));
  await until('deferred HERO applied', () => attempts === 2 && els.applyBtn.textContent === 'applied with this solve');
  assert.deepEqual(writes.map(([route,data]) => [route,data.expected,data.seat]),
    [['hero','game.3',1],['solve','game.3',undefined],['hero','game.4',1]]);
  assert.equal(els.hero.disabled, false);
  assert.equal(els.stop.classList.contains('hidden'), true);
  assert.deepEqual(errors, []);
});

test('table, HERO and SOLVE pass the revision from each write to the next', async t => {
  const {els, writes, errors, adopted} = await lab(t, ({route,game,ok,data}) => {
    if (['table','hero','solve'].includes(route)) {
      game.meta = {...game.meta,revision:game.meta.revision+1};
      if (route === 'hero') game.hero = data.seat;
      return ok({ok:true,hero:game.hero,lock_state:game.meta});
    }
  });
  await adopted();
  const seat = els.modelBox.querySelector('select');
  seat.value = 'frozen';
  await seat.fire('change');
  els.hero.value = '1';
  await els.hero.fire('change');
  await els.solve.click();
  await until('solve request', () => writes.some(([route]) => route === 'solve'));
  assert.deepEqual(errors, []);
  assert.deepEqual(writes.map(([route,data]) => [route,data.expected]),
    [['table','game.3'], ['hero','game.4'], ['solve','game.5']]);
  await adopted();
});

test('Trust and STOP use the current game and run revisions', async t => {
  const {els, writes, adopted, errors} = await lab(t, ({route,game,ok}) => {
    if (route === 'session') {
      game.hero = 0;
      game.status = {trust:null,trust_seats:[1]};
    }
    if (route === 'trust') {
      game.meta = {...game.meta,revision:4,rnr_active:true};
      game.status.trust = 0.5;
      return ok({lock_state:game.meta});
    }
    if (route === 'solve') {
      game.meta = {...game.meta,revision:5};
      game.status.state = 'running';
      return ok({ok:true});
    }
    if (route === 'stop') {
      game.status.state = 'stopped';
      return ok({ok:true});
    }
  });
  await adopted();
  await until('trust dial', () => els.trust.querySelector('input'));
  const dial = els.trust.querySelector('input');
  dial.value = 50;
  await dial.fire('change');
  await until('RNR enabled', () => els.lockPanel.textContent.includes('unavailable with Trust'));
  await els.solve.click();
  await until('running', () => !els.stop.classList.contains('hidden'));
  await els.stop.click();
  await until('stopped', () => els.stop.classList.contains('hidden'));
  assert.deepEqual(errors, []);
  assert.deepEqual(writes.map(([route,data,url]) => [route,data.expected ?? new URL(url,'http://localhost').searchParams.get('expected')]),
    [['trust','game.3'], ['solve','game.4'], ['stop','game.5']]);
});

test('a known level 42 server keeps its original table and save API without the lock editor', async t => {
  savePrompt(t);
  const {els, writes, errors} = await lab(t, ({route,game,ok,session}) => {
    if (route === 'version') return ok({server_level:42});
    if (route === 'session') return ok({...session(),lock_state:undefined,locks:[]});
    if (route === 'status') return ok({state:'done',iteration:70,hero:game.hero});
    if (route === 'save') return ok({iteration:70});
    if (route === 'hero') { game.hero = 1; return ok({ok:true}); }
  });
  await until('legacy tree', () => els.ribbon.querySelector('.hist-chip'));
  assert.ok(els.lockPanel.classList.contains('hidden'));
  await els.saveGame.click();
  els.hero.value = '1';
  await els.hero.fire('change');
  await els.applyBtn.click();
  assert.deepEqual(writes.map(([route,data]) => [route,data]),
    [['save',{name:'OLD_TABLE'}],['hero',{seat:1}]]);
  assert.deepEqual(errors, []);
  await wait(20);
});

test('H-R3-1: deferred HERO does not auto-apply onto another tab revision', async t => {
  let heroAttempts = 0;
  const {els, writes, errors} = await lab(t, ({route, game, ok}) => {
    if (route === 'session' && !writes.length) game.iteration = 0;
    if (route === 'hero') {
      heroAttempts++;
      return httpError(400, 'solve the table first — hero mode freezes the other seats at their CURRENT strategies, which are uniform random before a solve');
    }
    if (route === 'solve') {
      // Simulate another tab switching HERO to SB (seat 0) and solving to revision 6
      game.hero = 0;
      game.iteration = 50;
      game.meta = {...game.meta, revision: 6, locks_moved: false};
      return ok({ok: true});
    }
  });
  await until('unsolved table', () => els.buildInfo.textContent === 'session resumed');
  els.hero.value = '1'; // Tab A chooses BB
  await els.hero.fire('change');
  await els.solve.click();
  await until('external revision synced', () =>
    /^done/.test(els.prog.querySelector('span').textContent)
    && /1 unapplied/.test(els.applyBtn.textContent));
  await wait(30);
  // Only the initial pre-solve /hero attempt (400) occurred; NO second /hero overwriting SB!
  // Tab A's staged BB choice remains unapplied in the dropdown rather than silently overwriting Tab B.
  assert.equal(heroAttempts, 1, 'deferred HERO must not overwrite another tab HERO on revision 6');
  assert.equal(els.hero.value, '1');
  assert.deepEqual(writes.map(([route, data]) => [route, data.expected]), [['hero', 'game.3'], ['solve', 'game.3']]);
  assert.deepEqual(errors, []);
});

test('M-R3-1: Trust slider mid-drag cancels cleanly when HERO/revision changes externally', async t => {
  const {els, writes, adopted, errors} = await lab(t, ({route, game, ok}) => {
    if (route === 'session' && !writes.length) {
      game.hero = 0; // SB is HERO, trust applies to BB (seat 1)
      game.status = {trust: null, trust_seats: [1]};
    }
    if (route === 'unlock') {
      // 409 triggers poll -> discovers another tab switched HERO to BB (seat 1) at rev 5
      game.hero = 1;
      game.status = {trust: null, trust_seats: [0]};
      game.meta = {...game.meta, revision: 5};
      return httpError(409, 'The preflop game changed.');
    }
    if (route === 'trust') return ok({lock_state: game.meta});
  });
  await adopted();
  await until('trust dial', () => els.trust.querySelector('input') && els.trust.textContent.includes('applies to BB'));
  const oldDial = els.trust.querySelector('input');
  oldDial.value = 25;
  await oldDial.fire('input'); // user begins dragging for SB HERO
  // Trigger external sync via 409 on lock removal
  await els.locks.querySelector('.lb-x').click();
  await until('trust re-rendered for new HERO', () => els.trust.textContent.includes('applies to SB'));
  // Firing change on the old detached slider must NOT send /trust to the new HERO
  await oldDial.fire('change');
  await wait(20);
  assert.equal(writes.filter(([r]) => r === 'trust').length, 0, 'stale Trust drag must not apply to new HERO');
  assert.equal(els.trust.querySelector('input').value, '100');
  assert.deepEqual(errors, ['409 — The preflop game changed.']);
});

// The keys that walk the line (web/js/line_keys.js), on the page as it is.
const LONG = 5; // decisions before the flop in the game below, SB and BB in turn
function longLine(path, publication) {
  const kind = d => d < LONG ? 'action' : 'pot_share';
  const step = d => ({ kind:kind(d), actor:d % 2, actor_pos:['SB','BB'][d % 2], chosen:path[d] ?? null, pot:1.5 + d,
    actions: d < LONG ? [{kind:'fold',label:'Fold',freq:.2}, {kind:'call',label:'Call 1 bb',to:1,freq:.3}, {kind:'raise',label:'Raise 2.5',to:2.5,freq:.2},
      {kind:'raise',label:'Raise 4',to:4,freq:.2}, {kind:'jam',label:'All-in 25',to:25,freq:.1}] : [] });
  const v = step(path.length);
  return {...v, positions:['SB','BB'], live:[true,true], invested:[.5,1], reach_prob:1, reach:Array(169).fill(1),
    strategy:v.actions.flatMap(a => Array(169).fill(a.freq)), publication, history:Array.from({length:path.length + 1}, (_, d) => step(d))};
}
/** A key pressed anywhere on the page: whether the page took it. */
function press(key, more = {}) {
  let taken = false;
  document.body.fire('keydown',{ key, code:'', target:document.body, preventDefault() { taken = this.defaultPrevented = true; }, ...more });
  return taken;
}
/** What the strip shows: the actions taken on the line, and which box is the one on screen. */
const strip = els => {
  const boxes = els.ribbon.querySelectorAll('.hist-seg');
  return [boxes.map(b => b.querySelectorAll('.hist-chip').findIndex(c => c.classList.contains('taken'))).join(' '),
    boxes.findIndex(b => b.classList.contains('current'))];
};
const shows = (els, line, at) => until(`${line} at ${at}`, () => { const [l, a] = strip(els); return l === line && a === at; });

test('the keys of Practice walk the line, one step each', async t => {
  const asked = [];
  let hold = null, release;
  const holds = () => { hold = new Promise(done => { release = () => { hold = null; done(); }; }); };
  const {els, page, errors, writes, adopted} = await lab(t, async ({route, data, game, ok}) => {
    if (route !== 'node') return undefined;
    asked.push(data.path.join(' '));
    await hold;
    return ok(longLine(data.path, game.meta));
  });
  await adopted();
  const tips = () => els.ribbon.querySelectorAll('.hist-seg').map(b => b.querySelectorAll('.hist-chip')
    .map(c => c.dataset.tip?.match(/Its key is (.)\./)?.[1] || '-').join(''));
  assert.deepEqual(tips(), ['FC12A']);
  press('1'); await shows(els, '2 -1', 1);
  press('c'); await shows(els, '2 1 -1', 2);
  assert.deepEqual(tips(), ['-----', '-----', 'FC12A'], 'only the decision on screen says them');
  press('a'); await shows(els, '2 1 4 -1', 3);
  assert.equal(press('r'), false, 'there are two raises here, so none is R');
  assert.equal(press('+'), false, 'no card comes before the flop');

  // Backspace has one place on this page: one press is one step
  press('Backspace'); await shows(els, '2 1 4 -1', 2);
  press('ArrowLeft'); await shows(els, '2 1 4 -1', 1);
  press('ArrowRight'); await shows(els, '2 1 4 -1', 2);
  press('ArrowLeft'); await shows(els, '2 1 4 -1', 1);
  press('c'); await shows(els, '2 1 4 -1', 2); // on the line already: it stays
  press('f'); await shows(els, '2 1 0 -1', 3); // another action: the line goes on from there

  // two keys at once: the second means the next decision, and a new publication in between takes none of them away
  holds();
  asked.length = 0;
  press('c'); press('c');
  assert.deepEqual(asked, ['2 1 0 1']);
  const again = page.refresh();
  assert.deepEqual(asked, ['2 1 0 1', '2 1 0 1']);
  release();
  await again;
  await until('the end of the line', () => strip(els)[1] === 5);
  assert.deepEqual([strip(els)[0].split(' ').slice(0, 5).join(' '), asked.at(-1), asked.length], ['2 1 0 1 1', '2 1 0 1 1', 3]);
  assert.equal(press('c'), false, 'the flop');
  // steps along the line do not wait
  holds();
  for (let i = 0; i < 3; i++) press('Backspace');
  release();
  await until('three back', () => strip(els)[1] === 2);
  assert.ok(!els.lockPanel.inert);

  // a window over the page, or a box that is typed in, has the keys
  const manager = document.querySelector('dialog');
  manager.setAttribute('open','');
  assert.ok(!press('c') && !press('Backspace'));
  manager.removeAttribute('open');
  assert.ok(!press('c',{ target:els.stack }));
  // another tab
  document.getElementById('view-preflop').classList.add('hidden');
  assert.equal(press('c'), false);
  document.getElementById('view-preflop').classList.remove('hidden');
  await wait(10);
  assert.equal(strip(els)[1], 2);
  assert.deepEqual([errors, writes], [[], []]);
});

test('keys that wait for a decision are dropped with its game, and when it cannot be read', async t => {
  let hold = null, release, fail = false, gone = false;
  const holds = () => { hold = new Promise(done => { release = () => { hold = null; done(); }; }); };
  const {els, game, errors, adopted, load} = await lab(t, async ({route, data, game, ok}) => {
    if (route === 'load' && gone) return reply(500,'the file is gone');
    if (route !== 'node') return undefined;
    const failed = fail;
    await hold;
    return failed ? reply(503,'temporarily unavailable') : ok(longLine(data.path, game.meta));
  });
  await adopted();
  // the read fails: what was pressed for the decision after it means nothing
  fail = true;
  holds();
  press('c'); press('1');
  release();
  await until('a way to try again', () => els.nodeTitle.querySelector('button'));
  assert.equal(press('c'), false, 'no decision is on screen');
  fail = false;
  await els.nodeTitle.querySelector('button').click();
  await shows(els, '1 -1', 1);
  assert.match(errors.splice(0).join(), /temporarily unavailable/);
  // another game is asked for: the keys meant the one before, also when it stays because the other cannot be read
  game.yes = true;
  holds();
  press('c'); press('c');
  gone = true;
  await load();
  gone = false;
  release();
  await shows(els, '1 1 -1', 2);
  await wait(30);
  assert.deepEqual(strip(els), ['1 1 -1', 2]);
  assert.match(errors.splice(0).join(), /the file is gone/);
  holds();
  press('c'); press('c');
  const loading = load();
  release();
  await loading;
  await until('the new game', () => strip(els)[1] === 0 && !els.lockPanel.inert);
  await wait(30);
  assert.deepEqual(strip(els), ['-1', 0]);
});

test('a key pressed while a lock is being set waits for the new numbers', async t => {
  let release;
  const {els, button, adopted} = await lab(t, async ({route, data, game, ok}) => {
    if (route === 'node') return ok(longLine(data.path, game.meta));
    if (route !== 'lock') return undefined;
    await new Promise(done => { release = done; });
    game.meta = {...game.meta, revision:game.meta.revision + 1};
    return ok({changed:true, locks:game.locks, lock_state:game.meta});
  });
  await adopted();
  const setting = button('LOCK RANGE').click();
  await until('the lock is on its way', () => !!release);
  press('1'); press('c');
  assert.deepEqual(strip(els), ['-1', 0]);
  release();
  await setting;
  await shows(els, '2 1 -1', 2);
});

test('in the ready-made charts the keys pass the seats that fold by themselves', async t => {
  // six seats; after a raise of the first the next two have no chart
  const SIX = ['UTG','HJ','CO','BTN','SB','BB'];
  let first = false; // the first seat has none either
  const chart = ({path, extend}) => {
    path = [...path];
    const forced = d => (first && d === 0) || (path[0] === 1 && (d === 1 || d === 2));
    while (extend && forced(path.length)) path.push(0);
    const step = d => ({ kind:'action', actor_pos:SIX[d], pot:1.5 + d, chosen:path[d] ?? null, strategy_note:null, forced:forced(d),
      actions:[{kind:'fold',label:'Fold',freq:.5}, ...(forced(d) ? [] : [{kind:'raise',label:'Raise 2.5 bb',to:2.5,freq:.5}])] });
    const v = step(path.length);
    return {...v, path, actor:path.length, positions:SIX, posts:[0,0,0,0,.5,1], invested:[0,0,0,0,.5,1], live:SIX.map(() => true),
      reach:Array(169).fill(1), strategy:v.actions.flatMap(a => Array(169).fill(a.freq)), note:null, chart:null, exportable:false, spr:null,
      game:{label:'Reg', variant_label:'2.5', depth:100}, history:Array.from({length:path.length + 1}, (_, d) => step(d))};
  };
  const {els, adopted} = await lab(t, ({route, url, data, ok}) => {
    if (route === 'rangelab') return ok({total:1, dirs:[], games:[{tag:'reg', label:'Reg', players:6, variants:[{key:'v', label:'v', open_bb:2.5, depths:[100]}]}]});
    if (route === 'node' && url.includes('rangelab')) return ok(chart(data));
  });
  await adopted();
  els.source.value = 'canonical';
  await els.source.fire('change');
  await shows(els, '-1', 0);
  press('r');
  await shows(els, '1 0 0 -1', 3);
  press('ArrowLeft'); await shows(els, '1 0 0 -1', 0);
  press('ArrowRight'); await shows(els, '1 0 0 -1', 3);
  press('Backspace'); await shows(els, '1 0 0 -1', 0);
  press('r'); await shows(els, '1 0 0 -1', 3); // on the line already
  press('f'); await shows(els, '1 0 0 0 -1', 4);
  // looking at such a seat after a click: it has no key of its own, and the next decision is one step on
  await els.ribbon.querySelectorAll('.hist-seg')[1].click();
  await shows(els, '1 0 0 0 -1', 1);
  assert.doesNotMatch(els.ribbon.querySelectorAll('.hist-seg')[1].querySelector('.hist-chip').dataset.tip, /Its key/);
  press('ArrowRight'); await shows(els, '1 0 0 0 -1', 3);
  // nothing to go back to
  first = true;
  els.canonDepth.value = '100';
  await els.canonDepth.fire('change');
  await shows(els, '0 -1', 1);
  assert.equal(press('ArrowLeft'), false);
  assert.deepEqual(strip(els), ['0 -1', 1]);
});
