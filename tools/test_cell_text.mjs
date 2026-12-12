// Plain black or white text on the hand grids (web/js/cell_text.js).
import assert from 'node:assert/strict';
import { parseColor, over, contrast, textOn, pickText, splitBackground, cellRegions, tagBox, subBox,
  WHITE, BLACK } from '../web/js/cell_text.js';
import { Browser } from '../web/js/browse.js';

// ----- colours -----
assert.deepEqual(parseColor('#fff'), [255, 255, 255, 1]);
assert.deepEqual(parseColor('#5ca75f'), [92, 167, 95, 1]);
assert.deepEqual(parseColor('rgb(217, 204, 38)'), [217, 204, 38, 1]);
assert.deepEqual(parseColor('rgba(0, 0, 0, 0.5)'), [0, 0, 0, 0.5]);
assert.deepEqual(parseColor('hsl(0 100% 50%)').map(Math.round), [255, 0, 0, 1]);
assert.deepEqual(parseColor('hsl(120 100% 25%)').map(Math.round), [0, 128, 0, 1]);
assert.equal(parseColor('var(--accent)'), null);
assert.equal(parseColor(''), null);
assert.deepEqual(over([255, 255, 255], 0.5, [0, 0, 0]), [127.5, 127.5, 127.5]);

// ----- black or white on one colour -----
// the action colours and the dark cell: white, as on the strategy tiles
for (const c of ['#4a78c8', '#5ca75f', '#e8484c', '#c24345', '#a23a3c', '#7c3134', '#7d3ca3', '#1a1a1a', '#3d3d3d']) {
  assert.equal(textOn(c), WHITE, `white on ${c}`);
}
// the EV and EQ scales: white on the reds, black from gold to green
const ev = t => `hsl(${(t * 130).toFixed(0)} 70% 50%)`;
const eq = v => `hsl(${(v * 130).toFixed(0)} 75% 52%)`;
assert.equal(textOn(ev(0)), WHITE);
assert.equal(textOn(ev(0.15)), WHITE);
assert.equal(textOn(ev(0.5)), BLACK, 'yellow');
assert.equal(textOn(ev(1)), BLACK, 'bright green');
assert.equal(textOn(eq(0.1)), WHITE);
assert.equal(textOn(eq(0.47)), BLACK);
assert.equal(textOn(eq(0.9)), BLACK);
// the other player's range bar (orange at 90% on the cell), the editor's orange
assert.equal(textOn(over(parseColor('#f28c26'), 0.9, [26, 26, 26])), WHITE);
assert.equal(textOn(over(parseColor('#ec8c29'), 0.85, [26, 26, 26])), WHITE);
// a colour that cannot be read falls back to white
assert.equal(textOn('eq(0.473)'), WHITE);
assert.ok(contrast(true, [26, 26, 26]) > 100 && contrast(false, [26, 26, 26]) === 0);
assert.ok(contrast(false, [255, 255, 255]) > 100 && contrast(true, [255, 255, 255]) === 0);

// ----- one piece of text on a cell -----
const yellow = parseColor(ev(0.5)), red = parseColor('#e8484c'), green = parseColor('#5ca75f');
const whole = rgb => [{ x0: 0, x1: 1, y0: 0, y1: 1, rgb }];
const fromBottom = (h, rgb) => [{ x0: 0, x1: 1, y0: 1 - h, y1: 1, rgb }];
const name = { x0: 0.07, x1: 0.43, y0: 0.10, y1: 0.24 };   // top left
const num = { x0: 0.55, x1: 0.93, y0: 0.80, y1: 0.93 };    // bottom right

assert.deepEqual(pickText([], name), { color: WHITE }, 'nothing painted: the dark cell');
assert.deepEqual(pickText(whole(yellow), name), { color: BLACK });
assert.deepEqual(pickText(whole(red), name), { color: WHITE });
// a half filled yellow cell: the name is on the dark part, the number on the bar
assert.deepEqual(pickText(fromBottom(0.5, yellow), name), { color: WHITE });
assert.deepEqual(pickText(fromBottom(0.5, yellow), num), { color: BLACK });
// the bar ends a hair under the top of the name, or covers a sliver of it:
// still one colour
assert.deepEqual(pickText(fromBottom(0.89, yellow), name, 3), { color: BLACK });
assert.deepEqual(pickText(fromBottom(0.77, yellow), name, 3), { color: WHITE });
// the bar's top edge runs through the middle of the name: no one colour
// reads, so the letters are split where the background changes
const cut = pickText(fromBottom(0.83, yellow), name);
assert.ok(cut.split, 'split');
assert.equal(cut.rest, WHITE);
assert.deepEqual(cut.split.map(r => r.color), [BLACK]);
// on the action colours the same cut needs no split: white reads on all of it
assert.deepEqual(pickText(fromBottom(0.83, green), name), { color: WHITE });
assert.deepEqual(pickText([{ x0: 0, x1: 0.2, y0: 0, y1: 1, rgb: red }, { x0: 0.2, x1: 1, y0: 0, y1: 1, rgb: green }], name), { color: WHITE });
// per-combo columns: the number half on the dark cell, half on a yellow column
const cols = [{ x0: 0, x1: 0.75, y0: 0.97, y1: 1, rgb: red }, { x0: 0.75, x1: 1, y0: 0.3, y1: 1, rgb: yellow }];
const half = pickText(cols, num, 4);
assert.ok(half.split);
assert.deepEqual(half.split.map(r => r.color), [BLACK], 'only what is behind the number counts');
// one digit of four on the dark cell, the rest on a yellow column: black
// would lose that digit whole, so the number is split although three
// quarters of it would read
const one = [{ x0: 0.645, x1: 1, y0: 0.3, y1: 1, rgb: yellow }];
assert.ok(pickText(one, num, 4).split, 'no digit is lost');
assert.deepEqual(pickText(one, { ...num, x0: 0.65 }, 3), { color: BLACK }, 'all three digits on the column');
// a later region lies on top of an earlier one
assert.deepEqual(pickText([...whole(yellow), ...whole(red)], name), { color: WHITE });

// the split as a CSS background: the bar's part, then the rest
{
  const bg = splitBackground({ rest: WHITE, split: [{ x0: 0.75, x1: 1, y0: 0.3, y1: 1, color: BLACK }] });
  assert.equal(bg.image, 'linear-gradient(#000,#000),linear-gradient(#fff,#fff)');
  assert.equal(bg.size, '25.000% 70.000%,100% 100%');
  assert.equal(bg.position, '100.000% 100.000%,0 0');
  const full = splitBackground({ rest: WHITE, split: [{ x0: 0, x1: 1, y0: 0.5, y1: 1, color: BLACK }] });
  assert.equal(full.position, '0.000% 100.000%,0 0');
}

// ----- reading a cell the grid code painted -----
const el = (cls, style = {}, children = []) => ({
  classList: { contains: c => cls.split(' ').includes(c) }, style, children,
});
const round = rs => rs.map(r => ({ ...r, x0: +r.x0.toFixed(3), x1: +r.x1.toFixed(3), y0: +r.y0.toFixed(3), y1: +r.y1.toFixed(3), rgb: r.rgb.map(Math.round) }));
// STRAT, one bar: stripes side by side, 60% high
{
  const cell = el('cell', {}, [
    el('bars', { opacity: '1', height: '60.0%' }, [
      el('', { width: '25%', backgroundColor: 'rgb(232, 72, 76)' }),
      el('', { width: '75%', backgroundColor: 'rgb(92, 167, 95)' }),
    ]),
    el('fill', { height: '0', opacity: '0' }),
    el('tag'), el('sub'),
  ]);
  assert.deepEqual(round(cellRegions(cell)), [
    { x0: 0, x1: 0.25, y0: 0.4, y1: 1, rgb: [232, 72, 76] },
    { x0: 0.25, x1: 1, y0: 0.4, y1: 1, rgb: [92, 167, 95] },
  ]);
}
// per-combo columns, each with its own height, one stacked from the top
{
  const cell = el('cell', {}, [
    el('bars', { opacity: '1', height: '100%', alignItems: 'flex-end' }, [
      el('', { width: '50.000%', height: '40.0%', backgroundColor: 'rgb(0, 0, 255)' }),
      el('', { width: '50.000%', height: '80.0%' }, [
        el('', { height: '25.00%', backgroundColor: 'rgb(255, 0, 0)' }),
        el('', { height: '75.00%', backgroundColor: 'rgb(0, 255, 0)' }),
      ]),
    ]),
    el('fill', { height: '0' }),
  ]);
  assert.deepEqual(round(cellRegions(cell)), [
    { x0: 0, x1: 0.5, y0: 0.6, y1: 1, rgb: [0, 0, 255] },
    { x0: 0.5, x1: 1, y0: 0.2, y1: 0.4, rgb: [255, 0, 0] },
    { x0: 0.5, x1: 1, y0: 0.4, y1: 1, rgb: [0, 255, 0] },
  ]);
}
// EV / EQ, one block from the bottom; hidden bars and fills paint nothing
{
  const cell = el('cell', {}, [
    el('bars', { opacity: '0' }, [el('', { width: '100%', backgroundColor: 'rgb(1, 2, 3)' })]),
    el('fill', { height: '30.0%', opacity: '1', backgroundColor: 'rgb(217, 204, 38)' }),
  ]);
  assert.deepEqual(round(cellRegions(cell)), [{ x0: 0, x1: 1, y0: 0.7, y1: 1, rgb: [217, 204, 38] }]);
  const off = el('cell', {}, [el('bars', { opacity: '0' }, []), el('fill', { height: '50%', opacity: '0', backgroundColor: 'rgb(9, 9, 9)' })]);
  assert.deepEqual(cellRegions(off), []);
}
// the range editor's fill takes its colour from the style sheet, see-through;
// a faded hand (EXPLOIT) is painted at 42%
{
  const ed = el('cell', {}, [el('fill', { height: '100%', opacity: '0.5' })]);
  assert.deepEqual(round(cellRegions(ed, { fillColor: '#ffffff' })), [{ x0: 0, x1: 1, y0: 0, y1: 1, rgb: [141, 141, 141] }]);
  const rare = el('cell rare', {}, [el('fill', { height: '100%', opacity: '1', backgroundColor: 'rgb(255, 255, 255)' })]);
  assert.deepEqual(round(cellRegions(rare))[0].rgb, [122, 122, 122]);
}

// ----- where the ink is -----
{
  const m = { adv: 8.68, inkAsc: 10, inkDesc: 0, fAsc: 14.35, fDesc: 3.85, padL: 5, padT: 3, padR: 5, padB: 2, centre: false };
  const t = tagBox(m, 3, 70);
  assert.ok(Math.abs(t.x0 * 70 - 5) < 1e-9 && Math.abs(t.x1 * 70 - 31.04) < 1e-9);
  assert.ok(Math.abs(t.y0 * 70 - 7.35) < 1e-9 && Math.abs(t.y1 * 70 - 17.35) < 1e-9);
  const s = subBox(m, 4, 70);
  assert.ok(Math.abs(s.x1 * 70 - 65) < 1e-9 && Math.abs(s.x0 * 70 - 30.28) < 1e-9);
  assert.ok(Math.abs(s.y1 * 70 - 64.15) < 1e-9);
  // a word that starts at the left (Browse's WHY view)
  const l = subBox({ ...m, left: true }, 5, 70);
  assert.ok(Math.abs(l.x0 * 70 - 5) < 1e-9 && Math.abs(l.x1 * 70 - 48.4) < 1e-9);
  assert.ok(Math.abs(l.y1 * 70 - 64.15) < 1e-9);
  const c = tagBox({ ...m, centre: true }, 2, 22);
  assert.ok(Math.abs((c.x0 + c.x1) / 2 - 0.5) < 1e-9, 'the paint grid centres the name');
}

// ----- the combo tiles in EV and EQ: black letters on a bright colour -----
{
  const acts = [{ label: 'Fold', kind: 'fold' }, { label: 'Call', kind: 'call' }];
  const tile = (h, val) => Browser.prototype.handTile.call({ miniLabel: a => a.label },
    h, 0, 5, true, ['#00f', '#0f0'], acts, false, false, false, false, val);
  const h = { strategy: [0, 1], evs: [0, 1.49], ev: 1.49, eq: 0.473, reach: 1 };
  assert.match(tile(h, { mode: 'eq', color: eq }), /class="htb-h val ink"/, 'EQ 47% is yellow: black letters');
  assert.match(tile({ ...h, eq: 0.08 }, { mode: 'eq', color: eq }), /class="htb-h val"/, 'EQ 8% is red: white letters');
  assert.doesNotMatch(tile({ ...h, ev: null }, { mode: 'ev', color: () => ev(0.5) }), /ink/, 'no colour, no black letters');
  assert.doesNotMatch(tile(h, null), /ink/, 'STRAT tiles are as they were');
}

console.log('cell text: ok');
