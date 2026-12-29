// What the page shows of an error reply, and how long a message stays (web/js/api.js).
// node tools/test_error_text.mjs
import assert from 'node:assert/strict';
import { api, toast } from '../web/js/api.js';

const said = async (body, status = 400) => {
  globalThis.fetch = async () => ({ ok: false, status, text: async () => body });
  try { await api.status(); } catch (e) { return e.message; }
  throw new Error('an error reply must throw');
};

// GTOpen's own errors say at the end what to do: whole, however many sentences
const long = 'Nothing after "Bet 12.5 (150%)" on the flop is solved: the cutoff takes it only 0.0% of the time. ' +
  'To study this line, give that action some weight in NODE LOCKING on the flop and solve again.';
assert.ok(long.length > 180);
assert.equal(await said(long), `400 — ${long}`);
assert.equal(await said('  two   spaces\nsecond line'), '400 — two spaces', 'the first line, tidied');
assert.equal(await said('x'.repeat(5000)).then(t => t.length), '400 — '.length + 500, 'never without end');
assert.equal(await said(''), '400 — request failed');

// an error page of something in between (a proxy) is not GTOpen's text
globalThis.DOMParser = class { parseFromString(t) { return { body: { textContent: t.replace(/<[^>]*>/g, ' ') } }; } };
const page = await said(`<!doctype html><html><body><h1>502 Bad Gateway</h1><p>${'nginx '.repeat(200)}</p></body></html>`, 502);
assert.match(page, /^502 — 502 Bad Gateway nginx/);
assert.ok(page.length < 200);

globalThis.fetch = async () => { throw new TypeError('failed to fetch'); };
await assert.rejects(api.status(), /server unreachable/);

// ----- a message stays for as long as it takes to read: about 200 words a minute -----
{
  const el = {}, clock = globalThis.setTimeout;
  let stays = 0;
  globalThis.document = { getElementById: () => el };
  globalThis.setTimeout = (hide, ms) => { stays = ms; };
  const time = (...args) => { toast(...args); return stays; };
  assert.deepEqual([time('saved'), time('no answer', true)], [2500, 5000]);
  assert.ok(time(long, true) > 11000 && time(long, true) < 15000);
  assert.ok(time(long) === time(long, true), 'also one that is no error');
  globalThis.setTimeout = clock;
}

console.log('error text: ok');
