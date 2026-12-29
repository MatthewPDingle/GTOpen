// OPPONENTS on the real page code (web/js/my_hands.js) against a small server
// made up here: the numbers follow the sessions and the hands they are counted
// in, also when one is deleted or a typed hand is changed.
// node tools/test_hand_them.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { readHistory } from '../web/js/hand_history.js';

const read = f => readHistory(readFileSync(new URL(`./fixtures/${f}.txt`, import.meta.url), 'utf8')).hands;
const db = new Map(), put = (name, hands) => db.set(name, { v: 1, name, bb: 1, hands, summary: { hands: hands.length } });
const played = read('hands_coinpoker');
put('Mine', read('hands_sample')); put('Other', played.slice(1)); put('Third', played.slice(0, 1));
// typed in at a table with a straddle: another game, not counted in any view
put('Straddled', played.slice(0, 2).map(h => ({ ...h, odd: undefined, straddle: { seat: 0, to: 2 } })));
// the oldest one: hands of Other as an earlier GTOpen left them, which could not read them yet
put('Before', played.slice(1).map(h => ({ ...h, odd: 'the amounts do not add up' })));
// two more tables, deleted one after the other
for (const name of ['Fourth', 'Fifth']) put(name, played.map(h => ({ ...h, id: `${h.id} ${name}` })));
let slow = 0, held = null, broken = [];
const routes = {
  '/api/version': () => ({ version: '1', server_level: 99 }),
  '/api/hands': () => ({ sessions: [...db].map(([name, doc]) => ({ name, summary: doc.summary })) }),
  '/api/hands/get': async b => {
    await wait(slow);
    if (broken.includes(b.name)) return null;
    if (held && b.name === 'Mine') { const h = held; held = null; await h.until; }   // this one answer comes late
    return { doc: db.get(b.name), results: {} };
  },
  '/api/hands/save': b => { db.set(b.name, b.doc); return { ok: true }; },
  '/api/hands/delete': b => { db.delete(b.name); return { ok: true }; },
  '/api/hands/status': () => ({ running: false }),
};
globalThis.fetch = async (url, opt = {}) => {
  const got = await routes[String(url).split('?')[0]]?.(opt.body ? JSON.parse(opt.body) : {});
  return got ? reply(200, got) : reply(400, { error: 'none' });
};

const { initMyHands } = await import('../web/js/my_hands.js');
const els = Object.fromEntries(['main', 'sessions', 'drop', 'file', 'liveOpen', 'live', 'addNote', 'count'].map(k => [k, new El('div')]));
document.body.append(...Object.values(els));
const models = [];
const app = initMyHands({ els, toast: t => assert.fail(t), openHand() {}, openModel: m => models.push(m) });
await app.show();
const pick = async sel => { await els.main.querySelector(sel).click(); await wait(20); };
const open = async name => { await els.sessions.querySelector(`.mh-lib[data-name="${name}"]`).click(); await wait(30); };
const counted = () => +(words(els.main).match(/All other players together, in ([\d,]+) hands?/) || [])[1];
await until('the sessions are there', () => els.sessions.querySelector('.mh-lib'));

await open('Mine');
await pick('[data-act="view"][data-v="them"]');
const mine = counted();
assert.ok(mine > 0);
await pick('[data-act="pool"][data-v="all"]');
await until('all sessions are read', () => counted() > 0);
const all = counted();
assert.ok(all > mine + 1, `${all} hands in all of them, ${mine} in one`);
await pick('[data-act="model"]');
assert.equal(models.length, 1);
assert.match(models[0].note, new RegExp(`${all} hands`));
// hands that are not counted are named by what the reader said of them, the most common first
// (Fourth and Fifth: a straddle, an extra blind and a splash pot each; the two typed in with a
// straddle; two that neither Other nor Before could read; and the tournament hand of Mine, a
// session of cash games)
assert.match(words(els.main), /11 hands are left out: a straddle \(4\), an extra blind was posted \(2\), a splash pot \(2\), other reasons \(3\)\./);

// ----- the boxes of the two filters are about the hands that are counted -----
const box = async k => { await pick(`[data-act="fpop"][data-k="${k}"]`); return words(els.main.querySelector('#mh-pop')); };
assert.match(await box('seats'), /HJ 3/, 'a seat of the other sessions, with their hands');
assert.match(await box('date'), /Played 2 May to 6 Dec 2026/);
await pick('#mh-pop [data-act="fday"]');   // the last day played, of all of them
assert.equal(counted(), mine);
await pick('[data-act="fclear"]');
await box('seats');
await pick('#mh-pop [data-act="fpick"][data-v="HJ"]');
assert.equal(counted(), 3);
assert.match(words(els.main.querySelector('#mh-fsum')), new RegExp(`3 of ${all + 11} hands`));
await pick('[data-act="pool"][data-v=""]');
assert.ok(!els.main.querySelector('#mh-pop'), 'the open box was about all the sessions');
assert.match(words(els.main), /No hand passes these filters/);
assert.doesNotMatch(await box('seats'), /UTG|HJ 3/);
assert.match(await box('date'), /Played 6 Dec 2026/);
await pick('[data-act="fclear"]');
assert.equal(counted(), mine);
await pick('[data-act="pool"][data-v="all"]');
await until('all sessions are counted again', () => counted() === all);

// ----- a session is deleted: its hands are out of the numbers -----
slow = 60;
const gone = els.sessions.querySelector('[data-del="Other"]').click();
await until('the sessions are read again', () => /Reading your sessions/.test(words(els.main)));
await gone;
assert.ok(!els.main.querySelector('[data-act="model"]'), 'nothing to make a player of yet');
await until('they are counted again', () => counted() > 0);
const left = counted();
assert.ok(left < all && left >= mine, `${left} of ${all}`);
await pick('[data-act="model"]');
assert.match(models.at(-1).note, new RegExp(`${left} hands`));
slow = 0;

// ----- two are deleted, one after the other: what was read before the second comes too late -----
const late = held = {}; late.until = new Promise(r => { late.go = r; });
await els.sessions.querySelector('[data-del="Fourth"]').click();   // read again, up to the last one, Mine
await until('all but one are read', () => !held);
await els.sessions.querySelector('[data-del="Fifth"]').click();
await until('the rest is counted', () => counted() > 0);
const rest = counted();
assert.ok(rest < left && rest >= mine, `${rest} of ${left}`);
late.go(); await wait(30);
assert.equal(counted(), rest, 'the hands of the deleted session do not come back');

// ----- a session that cannot be read: the view says so, and reads it again when asked -----
put('Sixth', played.map(h => ({ ...h, id: `${h.id} Sixth` }))); put('Seventh', []);
broken = ['Sixth'];
const again = async () => { await els.main.querySelector('[data-act="pool-again"]').click(); };
await els.sessions.querySelector('[data-del="Before"]').click();
await until('it says one is missing', () => /1 of your 5 sessions could not be read and is not counted\. TRY AGAIN/.test(words(els.main)));
assert.equal(counted(), rest, 'the others are counted');
await pick('[data-act="model"]');
assert.match(models.at(-1).note, new RegExp(`${rest} hands\\. 1 session could not be read and is not in it\\.`));
broken = [...db.keys()];
await again();
await until('none can be read', () => /None of your sessions could be read\. TRY AGAIN/.test(words(els.main)));
assert.ok(!els.main.querySelector('[data-act="model"]') && !/There are no hands here/.test(words(els.main)));
broken = [];
await again();
await until('all of them are counted', () => counted() > rest);
assert.doesNotMatch(words(els.main), /could not be read/);
await pick('[data-act="model"]');
assert.doesNotMatch(models.at(-1).note, /could not be read/);

// ----- a hand that is not the last one is replaced by its corrected copy -----
await pick('[data-act="pool"][data-v=""]');
assert.equal(counted(), mine);
const table = () => words(els.main.querySelector('.mh-them'));
const before = table(), hands = db.get('Mine').hands;
const i = hands.findIndex((h, k) => k < hands.length - 1 && h.pre.some(s => s.a === 'raise' && s.p !== h.hero));
assert.ok(i >= 0);
db.get('Mine').hands = hands.map((h, k) => (k === i ? { ...h, id: `${h.id}b`, pre: h.pre.map(s => (s.p === h.hero ? s : { p: s.p, a: 'fold' })) } : h));
await pick('[data-act="view"]');   // the list of hands; the session is read again
await open('Third');
await open('Mine');
await pick('[data-act="view"][data-v="them"]');
assert.equal(counted(), mine);
assert.notEqual(table(), before, 'the corrected hand is counted');

// ----- nothing to count: the view says why, and not that a check is missing -----
await open('Straddled');
await pick('[data-act="view"][data-v="them"]');
assert.match(words(els.main), /The 2 hands here are left out: a straddle\./);
assert.doesNotMatch(words(els.main), /checked yet/);

console.log('hand them: ok');
process.exit(0);
