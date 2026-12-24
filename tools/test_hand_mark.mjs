// The user's own tag and note on a hand: node tools/test_hand_mark.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { TAGS, NOTE_MAX, markOf, setMark, applyMarks } from '../web/js/hand_mark.js';
import { emptyFilter, keeps, isOn, anyOn, toggle, kindText, pickCounts } from '../web/js/hand_filter.js';
import { readHistory } from '../web/js/hand_history.js';

// --- one hand ---
const h = { id: 'a' };
assert.deepEqual(markOf(h), { tag: '', note: '' });
setMark(h, { tag: 'blue' });
assert.deepEqual(h.mark, { tag: 'blue' });
setMark(h, { note: 'he had it <again> "x"\nline two' });
assert.deepEqual(h.mark, { tag: 'blue', note: 'he had it <again> "x"\nline two' }, 'a note leaves the tag alone');
setMark(h, { tag: '' });
assert.equal(markOf(h).note, 'he had it <again> "x"\nline two');
setMark(h, { note: '  \n' });
assert.ok(!('mark' in h), 'nothing left: no mark at all');
setMark(h, { note: 'fold ' });
assert.equal(h.mark.note, 'fold ', 'a space being typed is kept');
setMark(h, { tag: 'nonsense', note: 'x'.repeat(NOTE_MAX + 5) });
assert.equal(markOf(h).tag, '');
assert.equal(markOf(h).note.length, NOTE_MAX);
assert.deepEqual(markOf({ mark: { tag: 7, note: null } }), { tag: '', note: '' }, 'a file changed by hand');

// --- a newer copy of the session: only the marks are put on it ---
const doc = { hands: [{ id: 'a', bb: 1 }, { id: 'b', mark: { tag: 'pink', note: 'keep' } }], pre: { a: 1 } };
assert.equal(applyMarks(doc, new Map([['a', { tag: 'teal' }], ['gone', { note: 'x' }]])), 1);
assert.deepEqual(doc, { hands: [{ id: 'a', bb: 1, mark: { tag: 'teal' } }, { id: 'b', mark: { tag: 'pink', note: 'keep' } }], pre: { a: 1 } });
assert.equal(applyMarks({}, new Map([['a', { tag: 'teal' }]])), 0);

// --- the filter ---
const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
assert.ok(hands.length >= 4);
setMark(hands[0], { tag: 'blue' });
setMark(hands[1], { tag: 'pink', note: 'why call' });
setMark(hands[2], { note: 'ask about this' });
const rows = hands.map((hand, n) => ({ n, hand, worst: null, lost: 0 }));
const f = emptyFilter();
const left = () => rows.filter(r => keeps(f, r)).map(r => r.n);
assert.equal(left().length, rows.length);
assert.equal(kindText(f, 'mark'), 'all');
toggle(f, 'tags', 'blue');
assert.ok(isOn(f, 'mark') && anyOn(f));
assert.deepEqual(left(), [0]);
toggle(f, 'tags', 'pink');
assert.deepEqual(left(), [0, 1], 'tags are alternatives');
toggle(f, 'notes', 'with');
assert.deepEqual(left(), [1], 'a note narrows them');
assert.equal(kindText(f, 'mark'), 'blue, pink, with a note');
f.tags.clear();
assert.deepEqual(left(), [1, 2]);
const n = pickCounts(rows);
assert.deepEqual([n.tags, n.notes], [{ blue: 1, pink: 1 }, { with: 2 }]);

// every tag has its color, and none is a verdict's
const css = readFileSync(new URL('../web/css/app.css', import.meta.url), 'utf8');
for (const [k] of TAGS) assert.ok(css.includes(`.mh-dot.${k} {`), k);
assert.ok(!TAGS.some(([k]) => ['green', 'yellow', 'red'].includes(k)));

console.log('hand mark: ok');
