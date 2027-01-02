// My Hands, a check on the real page code (web/js/my_hands.js) against a small
// server that is made up here: what one session, one preflop game or one page
// has is never taken for another's, and no page writes away another one's hands.
// node tools/test_hand_run.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { readHistory } from '../web/js/hand_history.js';
import { act, newDraft, play, toHand } from '../web/js/live_hand.js';

// ----- the server: two sessions, a preflop game, and a worker that is told when it is done -----
const read = f => readHistory(readFileSync(new URL(`./fixtures/${f}.txt`, import.meta.url), 'utf8')).hands;
const SEATS = ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'];
/** A game in which the first call of a raise ends the betting, or with `of3` the big blind's: a flop of three. */
let of3 = false;
function node(path) {
  const did = path.map(k => ['fold', 'call', 'raise'][k]), raised = did.indexOf('raise');
  const live = SEATS.map((_, i) => did[i] !== 'fold');
  if (of3 && path.length >= 6) return { kind: 'pot_share', live, exportable3: true, reaches_all: live.map(x => (x ? Array(169).fill(0.4) : [])), actions: [] };
  if (!of3 && raised >= 0 && did.at(-1) === 'call') {
    const two = SEATS.map((_, i) => i === raised || i === did.length - 1);
    return { kind: 'pot_share', live: two, exportable: true, reaches_all: two.map(x => (x ? Array(169).fill(0.4) : [])), actions: [] };
  }
  if (path.length >= 6) return { kind: 'fold_win', live, actions: [] };
  const actions = [{ kind: 'fold', to: 0, label: 'Fold' }, { kind: 'call', to: raised >= 0 ? 2.5 : 1, label: 'Call' }, { kind: 'raise', to: raised >= 0 ? 8 : 2.5, label: 'Raise' }];
  return {
    kind: 'action', actor: path.length, actor_pos: SEATS[path.length], pot: 1.5, branch_probability: 0.1,
    actions: actions.map(a => ({ ...a, freq: 1 / 3 })), strategy: Array(3 * 169).fill(1 / 3),
  };
}
const db = new Map(), asked = [], failing = new Set();   // `failing`: paths whose next request does not get through
let running = null, done = 0, ran = null, shares = false;
let progress = {}, ended = {};   // what the server says besides of a running check, and of one that has ended
let toasts = null;   // what the page says at its edge, where that is expected
let card = true, gap = 0.0049;   // can the program use a graphics card; how far the Lab's game is from solved
let walked = () => {};   // told of every decision of the Lab that is asked for, which waits for what it returns
let late = null;   // the results of a running check are on their way until this promise is kept
let config = { positions: SEATS, stack: 100, posts: [0, 0, 0, 0, 0.5, 1], ante: 0 };
let locks_mark = null;   // the Lab's game has decisions that are locked
const routes = {
  '/api/version': () => ({ version: '1', server_level: 99 }),
  '/api/hands': () => ({ card, sessions: [...db].map(([name, s]) => ({ name, summary: s.doc.summary })) }),
  '/api/hands/get': async b => {
    const { doc, results, notes = {} } = structuredClone(db.get(b.name));
    if (b.results_only) await late;
    return b.results_only ? { results, notes } : { doc, results, notes };
  },
  '/api/hands/save': b => { const was = db.get(b.name); db.set(b.name, { ...was, doc: b.doc, results: b.fresh ? {} : was?.results || {} }); return { ok: true }; },
  '/api/hands/note': b => { const s = db.get(b.name); s.notes = { ...s.notes, [b.id]: { note: b.note } }; return { ok: true }; },
  '/api/hands/delete': b => { db.delete(b.name); return { ok: true }; },
  '/api/hands/run': b => { running = b.name; ran = b; return { ok: true }; },
  '/api/hands/status': () => (running ? { running: true, name: running, done, total: 9, seconds: 0, ...progress } : { running: false, ...ended }),
  '/api/share': () => ({ on: true, hands: true }),
  '/api/preflop/session': () => ({ config, locks_mark, state: 'done', iteration: 500, seats: [], publication: { gap_total: gap } }),
  '/api/preflop/node': async b => { await walked(); await wait(0); return node(b.path || []); },
  '/api/preflop/action-evs': () => ({ evs: Array.from({ length: 3 * 169 }, (_, i) => Math.floor(i / 169)) }),
  '/api/preflop/export3': () => ({ ranges: ['AA,T9o', 'KK,T9o', 'QQ'], rake_pct: 5, rake_cap: 3 }),
  '/api/preflop/export': () => ({ range_oop: 'AA,AQo,KJo', range_ip: 'AA,AQo,KJo', pot_bb: 5.5, eff_stack_bb: 97.5, positions: ['BB', 'BTN'] }),
};
globalThis.fetch = async (url, opt = {}) => {
  const path = String(url).split('?')[0], said = opt.body ? JSON.parse(opt.body) : {};
  asked.push(path);
  if (failing.delete(path)) throw new TypeError('Failed to fetch');
  if (path === '/api/hands/get' && !db.has(said.name)) return reply(404, 'no such session of hands');
  return routes[path] ? reply(200, await routes[path](said)) : reply(400, { error: 'none' });
};

const { initMyHands } = await import('../web/js/my_hands.js');
/** One open page, with the clicks the test needs. */
async function page(listed = true) {
  const els = Object.fromEntries(['main', 'sessions', 'drop', 'file', 'liveOpen', 'live', 'addNote', 'count'].map(k => [k, new El('div')]));
  document.body.append(...Object.values(els));
  const app = initMyHands({ els, toast: text => (toasts ? toasts.push(text) : assert.fail(text)), openHand() {}, namesLab: () => shares });
  await app.show();
  if (listed) await until('the sessions are listed', () => els.sessions.querySelector('.mh-lib'));
  return {
    app, els, text: () => words(els.main),
    open: async name => { await els.sessions.querySelector(`.mh-lib[data-name="${name}"]`).click(); await wait(30); },
    check: () => { els.main.querySelector('[data-act="check"]').click(); },
  };
}
const saved = name => { const { doc, results } = db.get(name); return { hands: doc.hands.length, checked: Object.keys(doc.pre || {}).length, flops: Object.keys(doc.jobs || {}).length, solved: Object.keys(results).length, lost: doc.summary?.lost }; };
const LOST = { street: 0, pos: 'BB', pot: 10, actions: [{ label: 'Check', kind: 'check' }, { label: 'Bet 5', kind: 'bet', amount: 5 }], freqs: [0.5, 0.5], mine: [1, 0], evs: [6, 3.5], chosen: 1, loss: 2.5, path: [] };
/** The worker solves every flop of the session, each with a loss of 2.5 bb. */
const solveAll = name => { const s = db.get(name); for (const id of Object.keys(s.doc.jobs)) s.results[id] = { ok: true, decisions: [LOST], cut: null }; running = null; };

const A = read('hands_sample').filter(h => !h.tour), B = read('hands_coinpoker').filter(h => h.board.length >= 3 && h.flop.some(s => s.p === h.hero)).slice(0, 2);
assert.ok(A.length >= 3 && B.length === 2);
// B was checked before: two flops, 2.5 bb lost on each
const job = h => ({ id: h.id, hero: 0, combo: 'AsKd', steps: [], spot: { board: h.board.slice(0, 3).join(''), range_oop: '#0', range_ip: '#0', oop: [], ip: [] } });
const doneB = () => ({
  doc: {
    v: 1, name: 'B', bb: 1, hands: B, skips: {}, ranges: ['AA'], game: { text: 'a game', positions: [] }, summary: { checked: true, hands: 2, lost: 5 },
    pre: Object.fromEntries(B.map(h => [h.id, { decisions: [], cut: null, end: { kind: 'pot_share', two: true, live: [], held: [] } }])),
    jobs: Object.fromEntries(B.map(h => [h.id, job(h)])),
  },
  results: Object.fromEntries(B.map(h => [h.id, { ok: true, decisions: [LOST], cut: null }])),
});
const startA = () => db.set('A', { doc: { v: 1, name: 'A', bb: 1, hands: A, summary: { hands: A.length } }, results: {} });
// a hand whose flop three players saw, the user in the big blind, and what a check from before 1.81 kept of it: no job
const three = id => ({
  id, date: '2026-12-28 20:00', bb: 1, n: 6, hero: 5, cards: ['Td', '9s'], ante: 0, posts: [0, 0, 0, 0, 0.5, 1], seats: SEATS.map(pos => ({ pos, stack: 100 })),
  pre: [...[0, 1, 2].map(p => ({ p, a: 'fold' })), { p: 3, a: 'raise', to: 2.5 }, { p: 4, a: 'call', to: 2.5 }, { p: 5, a: 'call', to: 2.5 }],
  flop: [{ p: 4, a: 'check' }, { p: 5, a: 'check' }, { p: 3, a: 'bet', to: 5 }, { p: 4, a: 'fold' }, { p: 5, a: 'call', to: 5 }], turn: [], river: [], board: ['9d', '8d', '4s'],
});
const pre3 = { decisions: [], cut: null, end: { kind: 'pot_share', three: true, live: [], held: [0, 0, 0, 0.4, 0.4, 0.4] } };
const doneT = (ids, waiting = 0) => ({
  doc: {
    v: 1, name: 'T', bb: 1, hands: ids.map(three), jobs: {}, skips: {}, ranges: [], game: { text: '6 seats, 100 bb', positions: SEATS }, summary: { checked: true, hands: ids.length, lost: 0, waiting },
    pre: Object.fromEntries(ids.map(id => [id, pre3])),
  },
  results: {},
});

// ----- another session is looked at while the hands are walked, then the first one again: it shows what the check found -----
{
  startA(); db.set('B', doneB()); db.set('T', doneT(['t1', 't2']));
  const pc = await page();
  await pc.open('A');
  let goOn;
  const seen = new Promise(ok => { goOn = ok; });
  walked = () => seen;
  pc.check();
  await pc.open('B'); await pc.open('A');
  goOn();
  await until('the flops are being solved', () => asked.includes('/api/hands/run'));
  await wait(60);
  walked = () => {};
  assert.match(pc.text(), /1 checked in full · 3 in part.*IN SHORT/);
  solveAll('A');
  await until('the check has ended', () => !pc.app.busy());

  // CHECK THE REST of a session checked before flops of three were solved: they are walked again, and each result shows when it is there
  of3 = true; ran = null;
  await pc.open('T');
  walked = () => new Promise(ok => { goOn = ok; });
  pc.els.main.querySelector('[data-act="rest"]').click();
  await wait(20);
  await pc.open('B'); await pc.open('T');
  walked = () => {};
  goOn();
  await until('the flops are being solved', () => ran);
  assert.deepEqual(ran.jobs.map(j => [j.id, j.three.spot.ranges]), [['t1', ['AA,T9o', 'KK,T9o', 'QQ']], ['t2', ['AA,T9o', 'KK,T9o', 'QQ']]]);
  db.get('T').results.t1 = { ok: true, decisions: [{ ...LOST, players: 3 }], cut: null };
  done = 4;
  const row = id => words(pc.els.main.querySelector(`.mh-row[data-id="${id}"]`));
  await until('the first result shows', () => /2\.5$/.test(row('t1')));
  assert.match(row('t2'), /flop being solved/);
  running = null; of3 = false; done = 0;
  await until('the check has ended', () => !pc.app.busy());
}

// ----- a check that ended while no page was open: opening the session puts its numbers into the list -----
{
  // flops that lost nothing, and one hand's flop solved alone, with nothing left to solve before
  for (const stale of [{ lost: 5, per100: 250, waiting: 2 }, { lost: 0, per100: 0, waiting: 0 }]) {
    db.clear();
    db.set('A', { doc: { v: 1, name: 'A', bb: 1, hands: A, summary: { hands: A.length } }, results: {} });
    const left = doneB();
    left.doc.summary = { checked: true, hands: 2, ...stale };
    db.set('B', left);
    running = 'B';
    const pc = await page();
    assert.deepEqual(db.get('B').doc.summary, left.doc.summary, 'not while it still runs');
    running = null;
    await until('the page sees the end', () => !pc.app.busy());
    await pc.open('A');
    db.set('B', left);
    await pc.open('B');
    await until('the numbers are kept', () => db.get('B').doc.summary !== left.doc.summary);
    await pc.open('A');
    assert.match(words(pc.els.sessions), /B 2 hands 250 bb per 100 lost ✕/);
  }
  // the server hands a number back a hair off its last digit: the session is not written again each time it is opened
  db.clear();
  const near = doneB();
  near.doc.summary = { checked: true, hands: 2, lost: 5.000000000000001, per100: 250, waiting: 0 };
  db.set('B', near);
  asked.length = 0;
  await (await page()).open('B');
  assert.ok(!asked.includes('/api/hands/save'));
  // a flop of three that is left is not solved because the user took "include 3-way flops" away
  db.clear();
  db.set('T', doneT(['t1'], 1));
  localStorage.setItem('gtopen-hands-opts', '{"three":false}');
  asked.length = 0;
  await (await page()).open('T');
  localStorage.removeItem('gtopen-hands-opts');
  assert.ok(!asked.includes('/api/hands/save'));
}

// ----- a file is dropped once more while the list of sessions cannot be read -----
{
  db.clear();
  db.set('B', doneB());
  const pc = await page();
  const text = readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8');
  const file = (name, t, ms) => ({ name, text: async () => { await wait(ms); return t; }, arrayBuffer: async () => { await wait(ms); return new TextEncoder().encode(t).buffer; } });
  const drop = f => { pc.els.drop.fire('drop', { dataTransfer: { files: [f] } }); };
  drop(file('table1.txt', text, 0));
  await until('it is read in', () => db.size === 2);
  await wait(30);

  // dropped once more while the request for the list does not get through: the session the
  // file became before is not written over, nor does it leave the list
  const name = [...db.keys()].find(n => n !== 'B'), listed = () => pc.els.sessions.querySelectorAll('.mh-lib').length;
  db.get(name).results = { solved: 1 };
  failing.add('/api/hands');
  drop(file('table1.txt', text, 0));
  await until('the page has said something', () => /is not answering/.test(words(pc.els.addNote)));
  assert.deepEqual([db.get(name).results, db.size, listed()], [{ solved: 1 }, 2, 2]);

  // it brings the endings a session from before 1.48 lacks. Another page has checked that session meanwhile: its check stays
  db.get(name).doc.hands.forEach(h => { delete h.end; });
  await pc.open('B'); await pc.open(name);
  db.get(name).doc.game = { text: 'a newer game', positions: [] };
  const result = () => words(pc.els.main.querySelector('.mh-row[data-id="9001"] .net'));
  assert.equal(result(), '—');
  drop(file('table1.txt', text, 0));
  await until('the endings are in', () => db.get(name).doc.hands.some(h => h.end));
  await wait(30);
  assert.equal(db.get(name).doc.game.text, 'a newer game');
  assert.match(result(), /^[+−]\d/, 'and on the page');
}

// ----- a file without dates: its session is named after today on the user's own clock -----
{
  db.clear();
  const { els } = await page(false);
  const text = readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8').replace(/ - 2026\/[^\n]*/g, '');
  assert.ok(readHistory(text).hands.every(h => !h.date));
  process.env.TZ = 'Asia/Seoul';   // half past six in the evening in London is the next day there
  const day = globalThis.Date;
  globalThis.Date = class extends day { constructor(...a) { super(...(a.length ? a : [day.UTC(2026, 11, 25, 18, 36)])); } };
  els.drop.fire('drop', { dataTransfer: { files: [{ name: 'table1.txt', arrayBuffer: async () => new TextEncoder().encode(text).buffer }] } });
  await until('it is read in', () => db.size);
  globalThis.Date = day;
  assert.match([...db.keys()][0], / 26 Dec 2026$/);
  await wait(60);
}

// ----- a second file is dropped while the first one is still being read in: two sessions, no hand lost -----
{
  db.clear();
  const { els } = await page(false);
  const text = readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8');
  // another table of the same stakes on the same day: only the hands' numbers differ
  const table2 = text.replace(/(Hand #\D*)(\d+)/g, (_, a, n) => a + String(9e12 + Number(n)));
  const ids = t => readHistory(t).hands.map(h => h.id), kept = () => [...db.values()].map(s => [s.doc.file, s.doc.hands.map(h => h.id)]);
  assert.equal(new Set([...ids(text), ...ids(table2)]).size, 2 * ids(text).length);
  const drop = (name, t) => { els.drop.fire('drop', { dataTransfer: { files: [{ name, arrayBuffer: async () => new TextEncoder().encode(t).buffer }] } }); };
  const quick = globalThis.fetch;
  globalThis.fetch = async (...a) => { await wait(20); return quick(...a); };   // both ask for the sessions before either is saved
  drop('table1.txt', text);
  await wait(10);
  drop('table2.txt', table2);
  await until('the second one is read in', () => kept().some(([file]) => file === 'table2.txt'));
  globalThis.fetch = quick;
  assert.deepEqual(kept(), [['table1.txt', ids(text)], ['table2.txt', ids(table2)]]);
  await wait(60);
}

// ----- a phone and a PC each begin a session with a typed hand -----
{
  db.clear();
  globalThis.confirm = () => true;
  const G = { seats: 6, sb: 1, bb: 2, stack: 200 };
  /** Folded round to the user's raise on the button, and everybody folds. */
  const draft = cards => {
    let d = { ...newDraft(G, 3), cards };
    for (let i = 0; i < 12 && play(d).turn >= 0; i++) { const s = play(d); d = act(d, s.turn === 3 ? 'raise' : 'fold', 6); }
    return d;
  };
  const typed = (id, cards) => toHand(draft(cards), { id, date: '2026-12-26 20:00' });
  const live = { game: G, unit: '$' };
  db.set('Live', { doc: { v: 1, name: 'Live', title: 'Live', bb: 2, live, hands: [typed('one', ['Ah', 'Kh']), typed('two', ['Qs', 'Qd'])], summary: { typed: true, hands: 2, last: '2026-12-26 20:00', live } }, results: {} });
  const type = async (p, cards, session = 'Live') => {
    await p.els.live.querySelector('[data-l="close"]')?.click(); await wait(20);
    localStorage.setItem('gtopen-live-hand', JSON.stringify({ d: draft(cards), unit: '$', session, title: 'Live', at: Date.now() }));
    await p.els.liveOpen.click(); await wait(20);
    await p.els.live.querySelector('[data-l="save"]').click(); await wait(60);
  };
  const pc = await page(), phone = await page();
  // each begins a session of its own, and the PC does not know yet of the phone's
  await type(phone, ['5c', '5d'], null);
  await type(pc, ['4c', '4d'], null);
  assert.deepEqual([...db].slice(1).map(([name, s]) => [name, s.doc.title, s.doc.hands.map(h => h.cards.join(''))]),
    [['Live 2', 'Live (2)', ['5c5d']], ['Live 3', 'Live (3)', ['4c4d']]], 'the PC takes a name that is free now');

  // CHECK THE NEW HAND: the others keep their check, unless the Lab holds another game by then
  const press = async act => {
    const p = await page();
    await p.open('Live');
    await p.els.main.querySelector(`[data-act="${act}"]`).click();
    await until('the hands are checked', () => !p.app.busy());
    await wait(60);
    return p.text();
  };
  const add = (id, cards) => db.get('Live').doc.hands.push(typed(id, cards));
  const checked = () => Object.values(db.get('Live').doc.pre), lab = config;
  await press('check');
  for (const x of checked()) x.first = true;
  add('three', ['7c', '7d']);
  await press('new');
  assert.deepEqual([checked().length, checked().filter(x => x.first).length], [3, 2]);
  add('four', ['6c', '6d']);
  config = { ...lab, open_raises: [3] };   // as many seats and as deep, but another raise size
  await press('new');
  assert.deepEqual([checked().length, checked().filter(x => x.first).length], [4, 0], 'no hand keeps a check against the other game');
  config = lab;
  // a decision that was locked since makes it another game too, and with the same locks it is the same one
  assert.doesNotMatch(await press('check'), /locked decisions/);
  for (const keeps of [0, 3]) {
    for (const x of checked()) x.first = true;
    delete db.get('Live').doc.pre.four;
    locks_mark = 'c0ffee';
    assert.match(await press('new'), /locked decisions/, 'the line that names the game says so');
    assert.deepEqual([checked().length, checked().filter(x => x.first).length], [4, keeps]);
  }
  locks_mark = null;

  // one session on three pages: none writes away a hand that came in on another one, and the flop of three it has still waits
  db.get('Live').doc.hands.push(three('t1'));
  db.get('Live').doc.pre.t1 = pre3;
  const waiting = () => db.get('Live').doc.summary.waiting;
  const tablet = await page(), cards = () => db.get('Live').doc.hands.map(h => h.cards.join(''));
  const del = async id => {
    await pc.els.main.querySelector(`.mh-row[data-id="${id}"]`).click(); await wait(20);
    await pc.els.main.querySelector('[data-act="tdel"]').click(); await wait(60);
  };
  await pc.open('Live');
  await type(phone, ['Jc', 'Jd']);
  await type(pc, ['Ts', '9s']);
  assert.deepEqual(cards(), ['AhKh', 'QsQd', '7c7d', '6c6d', 'Td9s', 'JcJd', 'Ts9s'], 'a hand typed on the PC keeps the one typed on the phone');
  assert.equal(waiting(), 1);
  await type(tablet, ['8c', '8d']);
  await pc.open('Live 2'); await pc.open('Live');
  globalThis.confirm = () => { add('late', ['3c', '3d']); return true; };   // while the question stands there
  await type(tablet, ['8h', '8s']);
  await del('two');
  assert.deepEqual(cards(), ['AhKh', '7c7d', '6c6d', 'Td9s', 'JcJd', 'Ts9s', '8c8d', '8h8s', '3c3d'], 'and so does one deleted there');
  assert.deepEqual([db.get('Live').doc.summary.hands, waiting()], [9, 1]);
  assert.equal(pc.els.main.querySelectorAll('.mh-row').length, 9, 'the PC shows what is there now');
  // the only hand the PC knows of: its session goes with it only when no other hand came in
  globalThis.confirm = () => true;
  db.get('Live').doc.hands.splice(1);
  await pc.open('Live 2'); await pc.open('Live');
  await type(phone, ['Ac', 'Ad']);
  await del('one');
  assert.deepEqual(cards(), ['AcAd']);
  // a session that was deleted on the phone is not there again, and the page says so
  db.delete('Live');
  await type(pc, ['2c', '2d']);
  assert.match(words(pc.els.live), /it was deleted on another page/);
  assert.ok(!db.has('Live'));
}

// ----- another session is opened while the flops solved so far are on their way -----
{
  db.clear(); asked.length = 0;
  startA(); db.set('B', { ...doneB(), notes: { [B[0].id]: { note: 'mine' } } });
  const pc = await page();
  await pc.open('A');
  pc.check();
  await until('the flops are being solved', () => asked.includes('/api/hands/run'));
  await wait(60);
  let arrive;
  late = new Promise(ok => { arrive = ok; });
  asked.length = 0; done = 4;
  await until('the page asks for them', () => asked.includes('/api/hands/get'));
  await pc.open('B');
  const before = pc.els.main.innerHTML;
  assert.match(before, /data-tip="mine"/);
  arrive(); late = null;
  await wait(60);
  assert.equal(pc.els.main.innerHTML, before, 'the session that is open keeps its own flops and notes');

  // the same moment, and the user has written a note: it is sent, and not in what arrives
  await pc.open('A');
  const mark = () => pc.els.main.querySelector(`.mh-row[data-id="${A[0].id}"] .mh-mk`), at = El.prototype.getBoundingClientRect;
  El.prototype.getBoundingClientRect = () => ({ top: 10, bottom: 30, left: 10, right: 30, width: 20, height: 20 });   // (the box closes when its mark is nowhere)
  mark().click();
  const box = document.querySelector('.mh-markbox textarea');
  late = new Promise(ok => { arrive = ok; });
  asked.length = 0; done = 8;
  await until('the page asks once more', () => asked.includes('/api/hands/get'));
  box.value = 'he always calls'; box.fire('input', { target: box });
  await until('the note is sent', () => db.get('A').notes);
  await wait(20);
  arrive(); late = null;
  await wait(60);
  assert.equal(mark().dataset.tip, 'he always calls');
  // what another window writes later is not hidden by it
  db.get('A').notes = { [A[0].id]: { note: 'from the phone' } };
  await pc.open('B'); await pc.open('A');
  assert.equal(mark().dataset.tip, 'from the phone');
  El.prototype.getBoundingClientRect = at;

  running = null; done = 0;
  await until('the check has ended', () => !pc.app.busy());
}

// ----- another game is opened in the Preflop Lab while the hands are walked: no session of two games -----
{
  db.clear(); asked.length = 0;
  startA();
  const pc = await page(), lab = config;
  await pc.open('A');
  let steps = 0;
  walked = () => { if (++steps === 7) config = { ...lab, stack: 40 }; };   // in the middle of it, however busy this computer is
  pc.check();
  await until('some hands are walked', () => steps > 6);
  walked = () => {};
  await until('the check has ended', () => !pc.app.busy());
  assert.match(pc.text(), /The game in the Preflop Lab changed/);
  assert.deepEqual(saved('A'), { hands: A.length, checked: 0, flops: 0, solved: 0, lost: undefined });
  assert.ok(!asked.includes('/api/hands/run'));
  pc.check();
  await until('the flops are being solved', () => asked.includes('/api/hands/run'));
  assert.equal(db.get('A').doc.game.stack, 40, 'the next check is against that game');
  solveAll('A');
  await until('the second check has ended', () => !pc.app.busy());
  config = lab;
}

// ----- CHECK THE REST on a page that has the session as it was before another one changed it -----
{
  // one flop is left to solve. Another page has checked the hands against another game since, or added one
  const stale = async change => {
    db.clear();
    const half = doneB();
    delete half.results[B[1].id];
    db.set('B', half);
    const pc = await page();
    await pc.open('B');
    db.set('B', change(structuredClone(half)));
    ran = null;
    return pc;
  };
  const game2 = s => { s.doc.game.text = 'a newer game'; s.doc.ranges = ['KK']; s.results = {}; return s; };
  let pc = await stale(game2);
  pc.els.main.querySelector('[data-act="rest"]').click();
  await until('the rest is being solved', () => ran);
  assert.deepEqual(ran.jobs.map(j => j.spot.range_oop), ['KK', 'KK'], 'the flops of the check the session has now');
  running = null;
  await until('the check has ended', () => !pc.app.busy());
  // the same for one hand whose flop is solved again (two clicks are one run)
  pc = await stale(game2);
  await pc.els.main.querySelector(`.mh-row[data-id="${B[0].id}"]`).click(); await wait(20);
  const again = pc.els.main.querySelector('[data-act="why"]');
  asked.length = 0;
  again.click(); again.click();
  await until('that flop is being solved', () => ran);
  assert.deepEqual(ran.jobs.map(j => [j.id, j.spot.range_oop]), [[B[0].id, 'KK']]);
  assert.equal(asked.filter(path => path === '/api/hands/run').length, 1);
  running = null;
  await until('the check has ended', () => !pc.app.busy());

  // with SHARE SOLVES on the page writes the session before it solves the rest (a check from before 1.35 names no Lab export)
  shares = true;
  const own = { hands: A, pre: Object.fromEntries(A.map(h => [h.id, { decisions: [], cut: null, end: { kind: 'pot_share', two: true, live: [], held: [] } }])) };
  const named = A.find(h => h.board.length >= 3 && h.flop.some(s => s.p === h.hero));
  pc = await stale(() => ({ doc: { ...doneB().doc, ...own, game: { text: '6 seats, 100 bb', positions: SEATS }, jobs: { [named.id]: job(named) } }, results: {} }));
  const phone = id => { const more = structuredClone(db.get('B')); more.doc.hands.push({ ...B[0], id }); db.set('B', more); };
  phone('before');
  asked.length = 0;
  pc.els.main.querySelector('[data-act="rest"]').click();
  await until('the exports are being named', () => asked.includes('/api/preflop/node'));
  phone('meanwhile');
  await until('the rest is being solved', () => ran);
  assert.ok(db.get('B').doc.jobs[named.id].lab?.oop, 'the export was named');
  assert.deepEqual(db.get('B').doc.hands.slice(-2).map(h => h.id), ['before', 'meanwhile'], 'the hands added on the phone are kept');
  shares = false; running = null;
  await until('the check has ended', () => !pc.app.busy());
}

// ----- a check that leaves out the flops of three, with another game open in the Lab, and then with none -----
{
  const session = '/api/preflop/session', lab = [config, routes[session]];
  const own = doneT(['t1']).doc, two = doneB().doc, id = B[0].id;
  db.clear(); ran = null;
  db.set('T', { doc: { ...own, hands: [B[0], ...own.hands], pre: { ...own.pre, [id]: two.pre[id] }, jobs: { [id]: two.jobs[id] }, ranges: ['AA'] }, results: {} });
  localStorage.setItem('gtopen-hands-opts', '{"three":false}');
  config = { ...config, stack: 40 };
  const pc = await page(), at = sel => pc.els.main.querySelector(sel), row = id => words(at(`.mh-row[data-id="${id}"]`));
  await pc.open('T');
  at('[data-act="rest"]').click();
  await until('the rest is being solved', () => ran);
  await wait(60);
  assert.deepEqual(ran.jobs.map(j => j.id), [id]);
  assert.match(row(id), /flop being solved/);
  assert.match(row('t1'), /preflop only/, 'nobody solves this one');
  assert.match(pc.text(), /Checks against the Preflop Lab game: 6 seats, 100 bb/, 'not the one that is open there now');
  solveAll('T');
  await until('the check has ended', () => !pc.app.busy());

  // opened again with no game there: the tick is still on the page, to take them in
  routes[session] = undefined;
  const later = await page(), on = sel => later.els.main.querySelector(sel);
  await later.open('T');
  await until('the page knows', () => on('[data-act="check"]')?.disabled);
  assert.ok(!on('[data-act="rest"]'));
  const tick = on('[data-act="three3"]');
  tick.checked = true; tick.click();
  assert.match(words(on('[data-act="rest"]')), /CHECK THE REST · 1 HAND/);
  localStorage.removeItem('gtopen-hands-opts');
  [config, routes[session]] = lab;
}

// ----- a hand is typed in on the phone while the PC checks that session -----
{
  db.clear(); asked.length = 0;
  startA();
  const pc = await page(), ids = () => db.get('A').doc.hands.slice(A.length).map(h => h.id);
  const phone = id => { const more = structuredClone(db.get('A')); more.doc.hands.push({ ...B[0], id }); db.set('A', more); };
  await pc.open('A');
  let steps = 0;
  walked = () => { if (++steps === 7) phone('while they are walked'); };
  pc.check();
  await until('the flops are being solved', () => asked.includes('/api/hands/run'));
  walked = () => {};
  assert.deepEqual(ids(), ['while they are walked']);
  phone('while the flops are solved');
  solveAll('A');
  await until('the check has ended', () => !pc.app.busy());
  await wait(60);
  assert.deepEqual(ids(), ['while they are walked', 'while the flops are solved'], 'both are still there');
  assert.equal(saved('A').checked, A.length, 'and wait for their check');
  assert.ok(saved('A').lost > 0);
}

// ----- "GPU only" on a GTOpen that has no part for graphics cards: it would stop every check -----
for (const has of [true, undefined, false]) {
  db.clear(); asked.length = 0; ran = null;
  localStorage.setItem('gtopen-hands-opts', '{"gpuOnly":true}');
  card = has; gap = has ? 0.0049 : 0.8;
  startA();
  const pc = await page();
  await pc.open('A');
  await until('the game of the Lab', () => /Checks against/.test(pc.text()));
  assert.equal(!!pc.els.main.querySelector('[data-act="gpuonly"]'), has !== false, 'an older program does not say, and keeps the box');
  assert.equal(/rough solve/.test(pc.text()), !has, 'the game is far from solved');
  pc.check();
  await until('the flops are being solved', () => ran);
  assert.equal(ran.gpu_only, has !== false);
  solveAll('A');
  await until('the check has ended', () => !pc.app.busy());
  await wait(60);
  assert.equal(db.get('A').doc.game.gap, gap, 'it is kept with what it was checked against');
}

// ----- a check stops with an error while another session is open: the message is not about that one -----
{
  db.clear(); asked.length = 0; done = 0;
  startA(); db.set('B', doneB());
  const pc = await page();
  await pc.open('A');
  pc.check();
  await until('the flops are being solved', () => asked.includes('/api/hands/run'));
  await pc.open('B');
  [toasts, ended, running] = [[], { name: 'A', error: 'The disk is full.' }, null];
  await until('the check has ended', () => !pc.app.busy());
  await wait(60);
  assert.deepEqual([...new Set(toasts)], ['“A”: The disk is full.'], 'once from every page that followed it');
  assert.doesNotMatch(pc.text(), /The disk is full/);
  // that message goes by itself: the session still says it when it is opened, once
  await pc.open('A');
  assert.match(pc.text(), /The disk is full/);
  await pc.open('B'); await pc.open('A');
  assert.doesNotMatch(pc.text(), /The disk is full/);
  // and where it is the one on screen, the page says it there
  await pc.open('A');
  asked.length = 0;
  await pc.els.main.querySelector('[data-act="rest"]').click();
  await until('the flops are being solved again', () => asked.includes('/api/hands/run'));
  running = null;
  await until('the check has ended again', () => !pc.app.busy());
  await wait(60);
  assert.match(pc.text(), /The disk is full/);
  [toasts, ended] = [null, {}];

  // flops left out as too big took no time: the pace is of those that were solved
  progress = { done: 3, left: 3, seconds: 40 };
  await pc.els.main.querySelector('[data-act="rest"]').click();
  await until('three were left out', () => /3 left out/.test(pc.text()));
  assert.match(pc.text(), /running \d+ s/);
  assert.doesNotMatch(pc.text(), /a flop|about .* left/);
  progress = { done: 5, left: 3, seconds: 40 };
  await until('two are solved', () => /Solving flop 6 of 9/.test(pc.text()));
  assert.match(pc.text(), /20 s a flop/);
  solveAll('A'); progress = {};
  await until('the check is over', () => !pc.app.busy());
}

// ----- a session is deleted on another page while this one shows it -----
{
  const G = { seats: 6, sb: 1, bb: 2, stack: 200 }, live = { game: G, unit: '$' };
  let d = { ...newDraft(G, 3), cards: ['Ah', 'Kh'] };
  for (let i = 0; i < 12 && play(d).turn >= 0; i++) d = act(d, play(d).turn === 3 ? 'raise' : 'fold', 6);
  const hands = ['one', 'two'].map(id => toHand(d, { id, date: '2026-12-26 20:00' }));
  const show = async () => {
    db.clear();
    db.set('B', doneB());
    db.set('Live', { doc: { v: 1, name: 'Live', title: 'Live', bb: 2, live, hands, summary: { typed: true, hands: 2, live } }, results: {} });
    const pc = await page();
    await pc.open('Live');
    return pc;
  };
  const gone = (pc, how) => {
    assert.match(pc.text(), /This session is not there any more: it was deleted on another page\./, how);
    assert.deepEqual([...pc.els.sessions.querySelectorAll('.mh-lib')].map(e => e.dataset.name), ['B'], how);
  };
  let pc = await show();
  await pc.open('B');
  db.delete('Live');
  await pc.open('Live'); gone(pc, 'opened from the list');
  pc = await show();
  db.delete('Live');
  pc.check(); await wait(60); gone(pc, 'checked');
  assert.ok(!pc.app.busy());
  pc = await show();
  await pc.els.main.querySelector('.mh-row[data-id="two"]').click(); await wait(20);
  db.delete('Live');
  await pc.els.main.querySelector('[data-act="tdel"]').click(); await wait(60); gone(pc, 'one of its hands deleted');
  // a hand typed in for it is not lost: the next SAVE begins a session with it
  pc = await show();
  localStorage.setItem('gtopen-live-hand', JSON.stringify({ d, unit: '$', session: 'Live', title: 'Live', at: Date.now() }));
  await pc.els.liveOpen.click(); await wait(20);
  db.delete('Live');
  const save = async () => { await pc.els.live.querySelector('[data-l="save"]').click(); await wait(60); };
  await save();
  assert.match(words(pc.els.live), /deleted on another page\. Save the hand once more and it goes into a new one\./);
  await save();
  const [name, made] = [...db].at(-1);
  assert.deepEqual([db.size, /^Live 1-2/.test(name), made.doc.hands.map(h => h.cards.join(''))], [2, true, ['AhKh']]);
}

console.log('hand run: ok');
process.exit(0);
