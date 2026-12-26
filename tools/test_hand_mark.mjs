// The user's own tag and note on a hand: node tools/test_hand_mark.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { TAGS, NOTE_MAX, markOf, changed, isMarked, markWords } from '../web/js/hand_mark.js';
import { emptyFilter, keeps, isOn, anyOn, toggle, kindText, pickCounts } from '../web/js/hand_filter.js';
import { readHistory } from '../web/js/hand_history.js';

// --- one mark ---
const none = { tag: '', note: '' };
assert.deepEqual(markOf(undefined), none);
assert.ok(!isMarked(markOf(undefined)));
let m = changed(undefined, { tag: 'blue' });
assert.deepEqual(m, { tag: 'blue', note: '' });
m = changed(m, { note: 'he had it <again> "x"\nline two' });
assert.deepEqual(m, { tag: 'blue', note: 'he had it <again> "x"\nline two' }, 'a note leaves the tag alone');
assert.equal(markWords(m), 'he had it <again> "x"\nline two\n\nYour tag: blue.');
m = changed(m, { tag: '' });
assert.equal(m.note, 'he had it <again> "x"\nline two');
assert.deepEqual(changed(m, { note: '  \n' }), none, 'spaces alone are no note');
assert.equal(changed(m, { note: 'fold ' }).note, 'fold ', 'a space being typed is kept');
assert.deepEqual(markOf({ tag: 'nonsense', note: 7 }), none, 'a file changed by hand');
assert.equal(markWords(none), '');

// the server cuts a note at the same length
const server = readFileSync(new URL('../crates/server/src/hands.rs', import.meta.url), 'utf8');
assert.ok(server.includes(`const NOTE_MAX: usize = ${NOTE_MAX};`));

// --- the filter ---
const { hands } = readHistory(readFileSync(new URL('./fixtures/hands_sample.txt', import.meta.url), 'utf8'));
assert.ok(hands.length >= 4);
const marks = [{ tag: 'blue' }, { tag: 'pink', note: 'why call' }, { note: 'ask about this' }];
const rows = hands.map((hand, n) => ({ n, hand, worst: null, lost: 0, mark: markOf(marks[n]) }));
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
for (const [k] of TAGS) assert.ok(css.includes(`.${k}:is(.mh-dot, .mh-mk, .mh-mynote) {`), k);
assert.ok(!TAGS.some(([k]) => ['green', 'yellow', 'red'].includes(k)));

console.log('hand mark: ok');
