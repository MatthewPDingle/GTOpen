// "copy range" above the hand grids (web/js/range_copy.js) and what Browse
// offers there. Run: node tools/test_range_copy.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { wait } from './mini_dom.mjs';
import { rangeText, classEntries, initRangeCopy, toRoom } from '../web/js/range_copy.js';
import { Browser } from '../web/js/browse.js';
import { cardFromString, comboIndex } from '../web/js/cards.js';

const combo = (a, b) => comboIndex(cardFromString(a), cardFromString(b));

// ---- the text: a class where all its combos are alike, else the combos ----
const suits = ['c', 'd', 'h', 's'];
const aks = suits.map(s => combo('A' + s, 'K' + s));
assert.deepEqual(rangeText(aks.map(k => [k, 1])), { text: 'AKs', combos: 4 });
assert.deepEqual(rangeText(aks.map(k => [k, 0.25])), { text: 'AKs:0.25', combos: 1 });
assert.equal(rangeText(aks.slice(0, 3).map(k => [k, 1])).text, 'AcKc,AdKd,AhKh', 'one is on the board');
assert.equal(rangeText([[aks[0], 0.5], [aks[1], 0.125]]).text, 'AcKc:0.5,AdKd:0.125');
// what would be written as 0 is left out, and nothing is more than a whole combo
assert.deepEqual(rangeText([[aks[0], 0.0004], [aks[1], 0], [aks[2], NaN]]), { text: '', combos: 0 });
assert.deepEqual(rangeText([[aks[0], 1.0000001]]), { text: 'AcKc', combos: 1 });

// ---- a chart of classes: rows and columns as the page draws them, AA first ----
const chart = classEntries((i, j) => (i === 0 && j === 0 ? 1 : i === 0 && j === 1 ? 0.5 : i === 1 && j === 0 ? 0.25 : 0));
assert.equal(chart.length, 1326);
assert.deepEqual(rangeText(chart), { text: 'AA,AKs:0.5,AKo:0.25', combos: 6 + 4 * 0.5 + 12 * 0.25 });

// ---- what Browse offers ----
const hand = (a, b, reach, strategy) => ({ c1: cardFromString(a), c2: cardFromString(b), reach, strategy });
const browser = (over = {}) => Object.assign(Object.create(Browser.prototype), {
  player: 0, posLabel: p => ['BB', 'BTN'][p], filtersActive: () => false, handMatches: () => true,
  view: {
    node_type: 'action', player: 0, actions: [{ label: 'Check' }, { label: 'Bet 45 (75%)' }],
    players: [{ hands: [hand('Ah', 'Kh', 1, [0.25, 0.75]), hand('7d', '7c', 0.5, [1, 0])] }, { hands: [hand('Qs', 'Qd', 0.4, null)] }],
  },
}, over);
const read = b => b.copyRanges().map(r => [r.name, rangeText(r.entries).text]);
assert.deepEqual(read(browser()), [
  ["all of BB's hands here", 'AhKh,7d7c:0.5'],
  ['BB: Check', 'AhKh:0.25,7d7c:0.5'],
  ['BB: Bet 45 (75%)', 'AhKh:0.75'],
]);
assert.deepEqual(read(browser({ player: 1 })), [["all of BTN's hands here", 'QsQd:0.4']], 'the other player takes no action here');
assert.deepEqual(read(browser({ filtersActive: () => true, handMatches: (_, hi) => hi === 1 })), [
  ["all of BB's filtered hands here", '7d7c:0.5'], ['BB: Check', '7d7c:0.5'], ['BB: Bet 45 (75%)', ''],
]);
assert.deepEqual(browser({ view: null }).copyRanges(), [], 'the first decision is still on its way');
// the strategy of an action: how often a hand takes it, however much of it is here
const plays = b => b.copyRanges().map(r => r.strategy && rangeText(r.strategy).text);
assert.deepEqual(plays(browser()), [undefined, 'AhKh:0.25,7d7c', 'AhKh:0.75']);
const gone = browser();
gone.view.players[0].hands.push(hand('2d', '2c', 0, [0.5, 0.5]));
assert.deepEqual(plays(gone), plays(browser()), 'a hand that does not get here has no strategy to copy');

// EXPLOIT: the best reply the grid shows, not the solve's play
const best = over => browser({
  mode: 'exploit', path: [], exploitUnavailable: () => false,
  exploit: { exploiter: 0, player: 0, _path: '[]', hands: [{ ...hand('Ah', 'Kh', 1), br_strategy: [0, 1] }, { ...hand('7d', '7c', 0.5), br_strategy: [1, 0] }] },
  ...over,
});
assert.deepEqual(read(best()), [
  ["all of BB's hands here", 'AhKh,7d7c:0.5'], ["BB's best reply: Check", '7d7c:0.5'], ["BB's best reply: Bet 45 (75%)", 'AhKh'],
]);
assert.deepEqual(best({ exploit: null }).copyRanges(), [], 'the best reply is still on its way');

// ---- the menu: a range or a strategy, and the choice stays for the next time ----
document.body.innerHTML = '<div id="toast"></div><div id="wrap"><button aria-expanded="false">copy range</button><div class="view-menu copy-menu hidden"></div></div>';
const wrap = document.getElementById('wrap'), [button, menu] = wrap.children;
let copied = '', list = () => browser().copyRanges();
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { clipboard: { writeText: async t => { copied = t; } } } });
const follow = initRangeCopy(wrap, () => list());
const lines = () => menu.querySelectorAll('.vm-item').map(b => b.textContent + (b.disabled ? ' (off)' : ''));
const pick = async (what, k) => {
  if (menu.classList.contains('hidden')) await button.click();
  if (what) await menu.querySelectorAll('.seg button').find(b => b.textContent === what).click();
  assert.equal(menu.classList.contains('hidden'), false, 'the choice leaves the menu open');
  await menu.querySelectorAll('.vm-item')[k].click();
  await wait(1);
  assert.equal(menu.classList.contains('hidden'), true, 'a copy closes it');
  return [copied, document.getElementById('toast').textContent];
};
await button.click();
assert.deepEqual(lines(), ["all of BB's hands here1.5", 'BB: Check0.8', 'BB: Bet 45 (75%)0.8']);
assert.deepEqual(await pick('range', 1), ['AhKh:0.25,7d7c:0.5', 'copied: BB: Check, 0.8 combos']);
await button.click();
await menu.querySelectorAll('.seg button').find(b => b.textContent === 'strategy').click();
assert.deepEqual(lines(), ['BB: Check50.0%', 'BB: Bet 45 (75%)50.0%']);
assert.deepEqual(await pick(null, 0), ['AhKh:0.25,7d7c', 'copied: strategy of BB: Check, 50.0%']);
assert.deepEqual(await pick(null, 1), ['AhKh:0.75', 'copied: strategy of BB: Bet 45 (75%), 50.0%'], 'still the strategy');
list = () => browser({ player: 1 }).copyRanges();
await button.click();
assert.deepEqual(lines(), ["all of BTN's hands here0.4"], 'no action here, so only the hands');
assert.equal(menu.querySelectorAll('.seg').length, 0);
assert.equal((await pick(null, 0))[0], 'QsQd:0.4');

// ---- an open menu follows the grid, a shut one stays shut ----
list = () => browser().copyRanges();
follow();
assert.equal(menu.classList.contains('hidden'), true);
menu.classList.remove('hidden');
follow();
assert.deepEqual(lines(), ['BB: Check50.0%', 'BB: Bet 45 (75%)50.0%'], 'the lines of the decision on the grid now');
list = () => [];
follow();
assert.equal(menu.classList.contains('hidden'), true, 'nothing to copy any more');

// ---- in a narrow window a menu opens to the side that has room; the display menu too ----
{
  const wide = document.documentElement.clientWidth;
  document.documentElement.clientWidth = 390;
  const box = document.createElement('div');
  const opens = (left, right) => {
    box.className = 'view-menu flip';
    box.getBoundingClientRect = () => ({ left, right });
    toRoom(box);
    return box.classList.contains('flip') ? 'right' : 'left';
  };
  assert.equal(opens(40, 240), 'left', 'as in a wide window');
  assert.equal(opens(-51, 109), 'right');
  assert.equal(opens(230, 430), 'right');
  document.documentElement.clientWidth = wide;
}

// ---- both pages have the button with its menu behind it ----
const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
for (const id of ['copy-range', 'pfl-copy-range']) {
  assert.match(html, new RegExp(`id="${id}">\\s*<button[^>]*aria-expanded="false"[^>]*>[^<]*</button>\\s*<div class="view-menu copy-menu hidden"></div>`), id);
}
console.log('range copy: ok');
