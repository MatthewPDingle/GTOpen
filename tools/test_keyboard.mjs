// The parts of app.js for somebody who works with the keyboard, on the page's own markup.
// node tools/test_keyboard.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import './mini_dom.mjs';

const web = path => readFileSync(new URL(`../web/${path}`, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
document.body.innerHTML = web('index.html').replace(/[\s\S]*<body[^>]*>|<\/body>[\s\S]*/g, '');
const app = web('js/app.js'), $ = id => document.getElementById(id);
/** A piece of app.js, from its first words to its last. */
const piece = (from, to) => { const at = app.indexOf(from), end = app.indexOf(to, at) + to.length; assert.ok(at > 0 && end > at + to.length, from); return app.slice(at, end); };

// the "display" menu of Browse closes on Escape, and Browse keeps the hand that is picked
let browse = 0;
document.addEventListener('keydown', () => { browse++; });
new Function('$', 'browser', 'toRoom', piece("const viewMenu = $('view-menu');", '\nsyncViewMenu();\n'))($, { renderMatrix() {} }, () => {});
const menu = $('view-menu'), button = $('view-menu-btn'), shut = () => menu.classList.contains('hidden');
await button.click();
assert.ok(!shut() && button.classList.contains('open'));
const item = menu.querySelector('[data-fill]');
item.focus();
item.fire('keydown', { key: 'Escape' });
assert.deepEqual([shut(), button.classList.contains('open'), document.activeElement.id, browse], [true, false, 'view-menu-btn', 0]);
button.fire('keydown', { key: 'Escape' });
assert.equal(browse, 1, 'with the menu closed the key is for the page again');

// a card picked for the board keeps the focus, so the next one is a few Tabs away and not the whole page
const state = { board: [] }, RANKS = '23456789TJQKA', SUITS = 'cdhs';
new Function('$', 'state', 'RANKS', 'SUITS', 'SUIT_GLYPH', 'setupPlayers', 'fourDeadCards', 'renderBoardInput', `${piece('function renderDeckPicker()', '\n}\n')} renderDeckPicker();`)(
  $, state, RANKS, SUITS, { c: '♣', d: '♦', h: '♥', s: '♠' }, 2, () => '', () => {});
const cards = () => $('deck-picker').children;
assert.equal(cards().length, 52);
for (const k of [1, 14, 14, 40]) { // Ks, Kh, Kh again, Kc
  cards()[k].focus();
  await cards()[k].click();
  assert.ok(document.activeElement === cards()[k], `card ${k}`);
}
assert.deepEqual(state.board, ['Ks', 'Kc']);

console.log('keyboard: ok');
