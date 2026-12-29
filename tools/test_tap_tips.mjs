// Tips and a finger (web/js/tooltip.js, web/js/hand_line.js, the popup of a hand
// in web/js/browse.js): a finger cannot point, so a tap opens a tip, but not over
// what a tap does something else with.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El } from './mini_dom.mjs';
import { initTooltips, tapOpens } from '../web/js/tooltip.js';
import { createHandLine } from '../web/js/hand_line.js';
import { Browser } from '../web/js/browse.js';

const at = html => { const box = new El('div'); box.innerHTML = html; return box; };
const opens = (html, on) => { const n = at(html).querySelector(on); return tapOpens(n, n.closest('[data-tip]')); };

// ---- which tips a tap opens ----
// the numbers and words the keyboard stops at for their tip, on the page itself
const page = at(readFileSync(new URL('../web/index.html', import.meta.url), 'utf8').replace(/[\s\S]*<body[^>]*>|<\/body>[\s\S]*/g, ''));
const CONTROL = 'a, button, input, select, textarea, label, summary';
const texts = page.querySelectorAll('[data-tip]').filter(e => !e.closest(CONTROL) && e.id !== 'rep-canvas');
assert.ok(texts.filter(e => e.getAttribute('tabindex') === '0').length >= 10, 'the page still has such texts');
for (const e of texts) assert.equal(tapOpens(e, e), true, `a tap opens no tip on ${e.id || e.className}: ${e.dataset.tip}`);
// and what stands in one of them has the same tip
assert.equal(tapOpens(page.querySelector('#exploit-now'), page.querySelector('#exploit-now').closest('[data-tip]')), true);
const caption = page.querySelector('.bignum[data-tip]').querySelector('label');
Object.assign(caption, { localName: 'label', control: null }); // as in a browser
assert.equal(tapOpens(caption, caption.closest('[data-tip]')), true, 'the word over the number too');

// no tip where a tap does something: a control, a row that opens, a painted grid, the bars of a report
for (const e of page.querySelectorAll('button[data-tip], input[data-tip], select[data-tip], textarea[data-tip]')) {
  if (!e.matches('.info-dot') && !e.matches('[data-tip-click]')) assert.equal(tapOpens(e, e), false, e.id || e.className);
}
assert.equal(opens('<table><tr class="mh-row" tabindex="0"><td data-tip="when">12:30</td></tr></table>', 'td'), false);
// (the Preflop Lab's status line takes the keyboard too, but does nothing: the numbers in it have tips)
assert.equal(opens('<div id="pfl-status" tabindex="0"><span data-tip="the gap">gap 0.01</span></div>', 'span'), true);
assert.equal(opens('<div data-tip="the line"><button>Bet 33</button></div>', 'button'), false);
assert.equal(opens('<div class="matrix editor"><div class="cell" data-tip="AKs"></div></div>', '.cell'), false);
assert.equal(opens('<canvas id="rep-canvas" tabindex="0" data-tip="Ks7h2d"></canvas>', 'canvas'), false);
// ... and none on a box of the line over the grid, which goes to its decision;
// the boxes from before the flop and a straddle go nowhere
const line = '<div id="history-bar" tabindex="0" data-tip="Each box is one decision"><div class="hist-seg hist-preflop" data-tip="before the flop"><i></i></div>' +
  '<div class="hist-seg pfl-straddle-post" data-tip="A straddle"><b></b></div>' +
  '<div class="hist-seg"><div class="hist-head"><span>BB</span></div></div><div class="hist-seg" data-tip="Click to view this point"><div class="hist-cards"></div></div></div>';
for (const [on, tip] of [['span', false], ['.hist-cards', false], ['i', true], ['b', true], ['#history-bar', true]]) assert.equal(opens(line, on), tip, on);
// but on a ?, whatever it stands in
assert.equal(opens('<button class="info-dot" data-tip="why">?</button>', 'button'), true);
assert.equal(opens('<label data-tip="the field">Pot <button class="info-dot" data-tip="why">?</button><input></label>', 'button'), true);
assert.equal(tapOpens(page, null), false);
// a hand of the Preflop Lab's chart: its numbers where a tap has nothing else to
// do (while a solve runs, the ready-made charts), no tip where it is picked for a lock
assert.equal(opens('<div id="pfl-grid" class="matrix"><div class="cell" data-tip="AKs"><b></b></div></div>', 'b'), true);
assert.equal(opens('<div id="pfl-grid" class="matrix pfl-pickable"><div class="cell" role="button" tabindex="-1" data-tip="AKs"><b></b></div></div>', 'b'), false);

// ---- a tap, as a browser sends it: the pointer's events, the finger is up, then the mouse's ----
document.body.innerHTML = '<div id="number" data-tip="EV in chips">12.5</div><button id="dot" class="info-dot" data-tip="why">?</button><button id="go" data-tip="starts">GO</button>';
initTooltips();
const tip = document.getElementById('tip');
const shown = () => (tip.classList.contains('show') ? tip.textContent : null);
const send = async (types, on, pointerType) => { for (const type of types) await on.fire(type, { pointerType, clientX: 5, clientY: 5 }); };
const press = on => send(['pointerover', 'pointerdown'], on, 'touch');
const lift = on => send(['pointerup', 'mouseover', 'mousemove', 'mousedown', 'mouseup', 'click'], on, 'touch');
const tap = async on => { await press(on); await lift(on); };
const [number, dot, go] = document.body.children;
await press(number);
assert.equal(shown(), null, 'not while the finger is down: it may be going to scroll');
await lift(number);
assert.equal(shown(), 'EV in chips', 'the mouse events after a tap do not close it');
assert.equal(tip.classList.contains('tapped'), true, 'and it takes the next tap itself');
await press(go);
assert.equal(shown(), null, 'the next touch closes it');
await lift(go);
await new Promise(done => setTimeout(done, 450)); // as long as a mouse waits for a tip
assert.equal(shown(), null, 'a button does its job and shows no tip');
await tap(dot);
assert.equal(shown(), 'why');
await tap(dot);
assert.equal(shown(), 'why', 'a second tap on it: still there');
await tap(document.body);
assert.equal(shown(), null, 'a tap beside it closes it');
// a finger that scrolls: the browser takes the touch over
await press(number);
await number.fire('pointercancel', { pointerType: 'touch' });
assert.equal(shown(), null);
// a tap on the tip itself closes it and goes no further
await tap(number);
await press(tip);
assert.equal(shown(), null);
let kept = false;
await tip.fire('touchend', { cancelable: true, preventDefault() { kept = true; } });
assert.equal(kept, true, 'what is under the tip gets no click');

// ---- a mouse as before: a tip after a moment, away with a press, on a ? it stays ----
const hover = on => send(['pointerover', 'mouseover'], on, 'mouse');
const click = on => send(['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click'], on, 'mouse');
await hover(number);
assert.equal(shown(), null);
await new Promise(done => setTimeout(done, 450));
assert.equal(shown(), 'EV in chips');
assert.equal(tip.classList.contains('tapped'), false, 'the pointer goes through it');
await click(number);
assert.equal(shown(), null, 'a click opens no tip of a number');
await hover(dot);
await click(dot);
assert.equal(shown(), 'why', 'a click on a ? opens it');

// ---- the line under the Preflop Lab's chart: the hand a finger picked ----
const grid = at('<div class="cell" role="button"><i></i></div><div class="cell" role="button"></div>');
const [kjo, a5s] = grid.children, out = new El('div');
kjo.dataset.tip = 'KJo — 60% of combos still in range\nFold  10.0%\nRaise 2.5 bb  90.0%';
a5s.dataset.tip = 'A5s\nFold  0.0%\nRaise 2.5 bb  100.0%';
let redrawn; // what a browser does when the tip of the hand on the line changes
const Watch = globalThis.MutationObserver;
globalThis.MutationObserver = class { constructor(fn) { this.fn = fn; } observe(cell) { redrawn = () => { if (cell) this.fn(); }; } disconnect() { redrawn = () => {}; } };
const hand = createHandLine(grid);
globalThis.MutationObserver = Watch;
const touch = async on => { await on.fire('pointerdown', { pointerType: 'touch' }); await on.click(); };
await touch(kjo); // no chart yet
hand.show(out, '0', 'Showing <b>BTN</b>.');
assert.equal(out.innerHTML, 'Showing <b>BTN</b>.');
await touch(kjo.children[0]);
assert.equal(out.textContent, 'KJo — 60% of combos still in range · Fold\u00a010.0% · Raise 2.5 bb\u00a090.0%');
assert.equal(out.classList.contains('numbers'), true);
await touch(a5s);
assert.equal(out.textContent, 'A5s · Fold\u00a00.0% · Raise 2.5 bb\u00a0100.0%', 'the last one');
// the chart is drawn again as the solve goes on, or after a lock: the new numbers
a5s.dataset.tip = 'A5s\nFold  25.0%\nRaise 2.5 bb  75.0%';
hand.show(out, '0', 'Showing <b>BTN</b>.');
assert.equal(out.textContent, 'A5s · Fold\u00a025.0% · Raise 2.5 bb\u00a075.0%');
// EV above the chart: the hand's tip changes, and the line with it
a5s.dataset.tip = 'A5s: +0.31 bb\nFold: 0.00 bb  (25.0%)\nRaise 2.5 bb: +0.42 bb  (75.0%)';
redrawn();
assert.equal(out.textContent, 'A5s: +0.31 bb · Fold: 0.00 bb\u00a0(25.0%) · Raise 2.5 bb: +0.42 bb\u00a0(75.0%)');
// another decision: its own words, and so when the first one is open again
hand.show(out, '0/1', 'Showing <b>SB</b>.');
assert.equal(out.textContent, 'Showing SB.');
redrawn();
assert.equal(out.textContent, 'Showing SB.');
assert.equal(out.classList.contains('numbers'), false);
hand.show(out, '0', 'Showing <b>BTN</b>.');
assert.equal(out.textContent, 'Showing BTN.');
// no chart in between (another game, a flop): the same
await touch(kjo);
hand.clear();
await touch(kjo);
hand.show(out, '0', 'Showing <b>BTN</b>.');
assert.equal(out.textContent, 'Showing BTN.');
// a mouse has the tip; where a tap opens the tip the line stays as it is
await kjo.fire('pointerdown', { pointerType: 'mouse' });
await kjo.click();
assert.equal(out.textContent, 'Showing BTN.');
kjo.removeAttribute('role');
await touch(kjo);
assert.equal(out.textContent, 'Showing BTN.');

// ---- the popup of a hand in Browse, on its real grid ----
{
  document.body.innerHTML = '<div class="matrix"></div><button>EV</button>';
  const [matrix, other] = document.body.children;
  const onWindow = {}, listen = globalThis.addEventListener;
  globalThis.addEventListener = (type, fn) => { onWindow[type] = fn; };
  const b = Object.assign(Object.create(Browser.prototype), {
    els: { matrix }, lockOpen: false, canPickHands: () => true, lockSel: new Set(), picked: 0,
    renderHandsPanel() {}, drawEquityChart() {}, selectCell() { this.picked++; },
    handPop: document.createElement('div'),
    showHandPop(i, j, cell) { this.popCell = cell; },
  });
  document.body.append(b.handPop);
  b.buildMatrix();
  globalThis.addEventListener = listen;
  const cell = name => matrix.children.find(c => c.querySelector('.tag').textContent === name);
  // the finger comes down, goes up, and the browser sends the mouse's events
  const touch = async on => {
    await press(on);
    await on.fire('pointerup', { pointerType: 'touch' });
    const before = b.popCell;
    for (const type of ['mouseenter', 'mousedown']) await on.fire(type, { button: 0, buttons: 0 });
    assert.equal(b.popCell, before, 'not before the hand is picked: a browser may take the popup for all that the tap was for');
    await on.fire('click');
  };
  await touch(cell('KJo'));
  assert.deepEqual([b.popCell === cell('KJo'), b.picked], [true, 1], 'a tap on a hand picks it and opens its popup');
  await touch(cell('A5s').querySelector('.tag'));
  assert.equal(b.popCell, cell('A5s'), 'the next hand takes it over');
  await touch(cell('A5s'));
  assert.equal(b.popCell, null, 'the same hand again closes it');
  await touch(cell('A5s'));
  assert.equal(b.popCell, cell('A5s'), 'and opens it again');
  onWindow.scroll();
  assert.equal(b.popCell, null, 'it stands still while the page scrolls, so it goes');
  await touch(cell('A5s'));
  await press(other);
  assert.equal(b.popCell, null, 'a touch elsewhere closes it');
  await touch(cell('KJo'));
  await press(b.handPop);
  assert.equal(b.popCell, cell('KJo'), 'not yet: the finger is still on it, and what is below would get the tap');
  // the lock box is open: the taps pick hands for it, and nothing lies over the next one
  b.hideHandPop();
  b.lockOpen = true;
  const n = b.picked;
  await touch(cell('KJo'));
  assert.deepEqual([b.popCell, b.picked], [null, n + 1]);
  b.canPickHands = () => false; // another player's hands
  await touch(cell('KJo'));
  assert.equal(b.popCell, cell('KJo'));
  // a mouse: the popup comes with the pointer on the hand, and a click leaves it alone
  b.hideHandPop();
  await cell('KJo').fire('pointerover', { pointerType: 'mouse' });
  await cell('KJo').fire('mouseenter', {});
  assert.equal(b.popCell, cell('KJo'));
  await click(cell('KJo'));
  assert.equal(b.popCell, cell('KJo'));
  onWindow.scroll();
  assert.equal(b.popCell, cell('KJo'));
}

console.log('tap tips: ok');
