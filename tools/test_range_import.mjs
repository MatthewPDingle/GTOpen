// The range box of SETUP (web/js/range_editor.js): pasted text is applied as
// a whole or not at all. What the text may look like is the server's
// (crates/solver/src/range.rs). node tools/test_range_import.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { RangeEditor } from '../web/js/range_editor.js';

// the editor without its grid: only what applying a text touches
function editor(text) {
  const ed = Object.create(RangeEditor.prototype);
  return Object.assign(ed, {
    ranges: [new Float32Array(1326).fill(0.25), new Float32Array(1326).fill(1)], player: 0, drawn: 0,
    past: [[], []], future: [[], []], olderThan: [null, null],
    textEl: { value: text }, errorEl: { hidden: true, textContent: '' }, render() { this.drawn++; },
  });
}
const asked = [];
const reply = (status, body) => async (url, opts) => {
  asked.push([url, JSON.parse(opts.body)]);
  const text = typeof body === 'string' ? body : JSON.stringify(body);
  return { ok: status < 300, status, headers: { get: () => (typeof body === 'string' ? 'text/plain' : 'application/json') }, text: async () => text, json: async () => JSON.parse(text) };
};

// a text that reads replaces the range of the player on show, and only that one
globalThis.fetch = reply(200, { weights: new Array(1326).fill(0.5), combos: 663, compact: '' });
let ed = editor('[50]22+,A2s+[/50]');
ed.errorEl.hidden = false;
await ed.applyText();
assert.deepEqual(asked.at(-1), ['/api/range/parse', { text: '[50]22+,A2s+[/50]' }], 'the text goes as it was pasted');
assert.ok(ed.ranges[0].every(w => w === 0.5) && ed.ranges[1].every(w => w === 1));
assert.ok(ed.errorEl.hidden, 'an earlier message is gone');

// one that does not leaves every range alone, keeps the text and says why
globalThis.fetch = reply(400, '[50] has no [/50]');
ed = editor('AA,[50]KK');
await ed.applyText();
assert.ok(ed.ranges[0].every(w => w === 0.25) && ed.ranges[1].every(w => w === 1), 'nothing is half applied');
assert.equal(ed.drawn, 0);
assert.equal(ed.textEl.value, 'AA,[50]KK');
assert.equal(ed.errorEl.hidden, false);
assert.match(ed.errorEl.textContent, /^range error: .*\[50\] has no \[\/50\]/);

// the tip shows the forms the box reads
const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
assert.match(html, /id="range-text"[^>]*\[50\]QQ,JJ\[\/50\]/);
console.log('range import tests passed');
