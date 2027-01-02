// The keys that walk a line of play (web/js/line_keys.js), and what Browse does with them on its own page, against a
// small server made up here. What the Preflop Lab does with them is in test_preflop_locks.mjs.
// node tools/test_line_keys.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, wait } from './mini_dom.mjs';
import { pressed, actionKeys, nextCard, otherCard, walkByKeys } from '../web/js/line_keys.js';
import { setSpotPlayers } from '../web/js/api.js';
import { cardFromString } from '../web/js/cards.js';
import { buttonsOf, preflopHand, solveHand } from '../web/js/practice_deck.js';

// ------------------------------------------------ which key was pressed --
const was = (key, code = '') => pressed({ key, code });
assert.equal(was('f', 'KeyF'), 'F');
assert.equal(was('ㄹ', 'KeyF'), 'F', 'Korean letters are on');
assert.equal(was('а', 'KeyF'), 'F', 'Russian ones');
assert.equal(was('Process', 'KeyC'), 'C');
assert.equal(was('q', 'KeyA'), 'Q', 'a French keyboard has its Q where others have the A');
assert.equal(was('&', 'Digit1'), '1', '... and its 1 without Shift');
assert.equal(pressed({ key: '$', code: 'Digit4', shiftKey: true }), '$', 'a sign is not the number under it');
assert.equal(was(';', 'KeyZ'), ';', '... and not the letter another keyboard has there');
assert.equal(was('3', 'Numpad3'), '3');
for (const [key, code] of [['ArrowLeft', 'Numpad4'], ['ArrowRight', 'Numpad6'], ['ArrowUp', 'Numpad8'], ['End', 'Numpad1'], ['PageDown', 'Numpad3'], ['Insert', 'Numpad0']]) {
  assert.equal(was(key, code), key, 'the number pad with Num Lock off');
}
assert.equal(was('Process', 'Numpad1'), '1');
assert.equal(was('=', 'Equal'), '+', 'the + key without Shift');
assert.equal(was('+', 'Digit1'), '+', 'where a Swiss keyboard has it');
assert.equal(was('-', 'Digit6'), '-', '... and a French one the -');
assert.equal(was('_', 'Minus'), '-');
for (const key of ['Enter', ' ', 'Backspace', 'ArrowLeft', '?', '.']) assert.equal(was(key), key);

// ------------------------------------------------- the key of an action --
const acts = (...labels) => labels.map(label => ({ label, kind: { Fold: 'fold', Check: 'check', Call: 'call' }[label] || 'bet' }));
assert.deepEqual(actionKeys(acts('Check', 'Bet 1.82 (33%)', 'Bet 4.12 (75%)')), ['C', '1', '2']);
assert.deepEqual(actionKeys(acts('Fold', 'Call', 'Raise 12', 'All-in 97')), ['F', 'C', 'R', 'A'], 'all in is no size of its own');
assert.deepEqual(actionKeys(acts('Check', 'All-in 26')), ['C', 'A']);
assert.deepEqual(actionKeys([{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Complete 0.5 bb' }, { kind: 'raise', label: 'Raise 2.5 bb' },
  { kind: 'raise', label: 'Raise 4 bb' }, { kind: 'jam', label: 'All-in 100 bb' }]), ['F', 'C', '1', '2', 'A'], 'before the flop');
// Practice deals the same decisions with buttons of its own: they have the same keys
{
  const flop = solveHand({ hero: 0, cards: ['KsQs', 'AhJh'], positions: ['BB', 'BTN'], stack: 97.5, start: 5.5 }, [], ['Qs', 'Th', '6h']);
  const bet = (amount, label) => ({ kind: 'bet', amount, label });
  const checked = { kind: 'check', label: 'Check' }, third = bet(1.815, 'Bet 1.82 (33%)'), big = bet(4.125, 'Bet 4.12 (75%)'), jam = bet(97.5, 'All-in 97.5');
  for (const actions of [[checked, third], [checked, third, big], [checked, third, big, jam], [checked, third, jam], [checked, jam]]) {
    assert.deepEqual(actionKeys(actions), buttonsOf(flop, { street: 0, actions }).map(b => b.key));
  }
  const open = preflopHand({
    seat: 2, cards: 'AsKd', config: { positions: ['BTN', 'SB', 'BB'], stack: 100, posts: [0, 0.5, 1] },
    history: [
      { kind: 'action', actor_pos: 'BTN', chosen: 1, actions: [{ kind: 'fold' }, { kind: 'raise', to: 2.5 }] },
      { kind: 'action', actor_pos: 'SB', chosen: 0, actions: [{ kind: 'fold' }, { kind: 'jam', to: 100 }] },
    ],
  });
  const facing = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call 1.5 bb' }, { kind: 'raise', to: 9, label: '3-bet 9 bb' }, { kind: 'raise', to: 12, label: '3-bet 12 bb' }, { kind: 'jam', to: 100, label: 'All-in 100 bb' }];
  for (const actions of [facing, facing.filter((_, i) => i !== 3)]) {
    assert.deepEqual(actionKeys(actions), buttonsOf(open, { street: 'pre', actions }).map(b => b.key));
  }
}

// ------------------------------------------------------ the next card up --
assert.equal(nextCard('7h', 1, ['8h']), '9h', 'the 8 is on the board');
assert.equal(nextCard('7h', -1, []), '6h');
assert.equal(nextCard('As', 1, []), '2h');
assert.equal(nextCard('2s', -1, ['Ac']), 'Kc');
assert.equal(nextCard(undefined, 1, []), '2s');
assert.equal(nextCard(undefined, -1, []), 'Ac');
const all = new Set();
for (let card = nextCard(undefined, 1, ['Qs', 'Th', '6h']); !all.has(card); card = nextCard(card, 1, ['Qs', 'Th', '6h'])) all.add(card);
assert.equal(all.size, 49, 'every card comes by once');

// --------------------------------------- the same line on another card --
const go = index => ({ type: 'action', index }), deal = card => ({ type: 'card', card });
{
  const act = chosen => ({ kind: 'action', chosen }), box = card => ({ kind: 'card', card });
  // check, bet, call, the turn, check, check, the river, check
  const line = [go(0), go(1), go(1), deal('7h'), go(0), go(0), deal('2c'), go(0)];
  const boxes = [act(0), act(1), act(1), box('7h'), act(0), act(0), box('2c'), act(0), act(null)];
  let other = otherCard(line, boxes, 3, '8h');
  assert.deepEqual(other.line, [...line.slice(0, 3), deal('8h'), ...line.slice(4)], 'all that was played after it stays');
  assert.deepEqual(other.history, [...boxes.slice(0, 3), box('8h'), ...boxes.slice(4)]);
  assert.deepEqual([line[3], boxes[3]], [deal('7h'), box('7h')], 'the line before is left alone');
  other = otherCard(line, boxes, 3, '2c');
  assert.deepEqual(other.line, [...line.slice(0, 3), deal('2c'), go(0), go(0)], 'the river cannot be the same card');
  assert.deepEqual(other.history.slice(3), [box('2c'), act(0), act(0), box(null)], 'it has to be picked again');
}

// -------------------------------------------------------- when they count --
document.body.innerHTML = '<main><button></button><input><select></select><textarea></textarea><div class="view-menu hidden"><button></button></div>' +
  '<div id="box" role="dialog" class="hidden"></div></main>';
const spot = document.querySelector('main button'), menu = document.querySelector('.view-menu'), box = document.getElementById('box');
let on = true, reading = false;
const did = [], count = () => did.splice(0).join(' ');
const walk = walkByKeys({ shown: () => on, busy: () => reading, press: key => { did.push(key); return key !== 'X'; } });
/** Presses a key on `el` and says whether the page took it from the browser. */
function type(key, { el = spot, ...more } = {}) {
  let taken = false;
  el.fire('keydown', { key, code: '', target: el, preventDefault() { taken = this.defaultPrevented = true; }, ...more });
  return taken;
}
assert.ok(type('c'));
assert.equal(type('x'), false, 'what does nothing is left to the browser');
assert.equal(count(), 'C X');
// typing, copying, a key something on the page has taken, another tab, keys that are nobody's
for (const el of document.querySelectorAll('input, select, textarea')) type('c', { el });
for (const mod of ['ctrlKey', 'metaKey', 'altKey', 'defaultPrevented']) type('c', { [mod]: true });
const note = new El();
note.isContentEditable = true;
document.body.append(note);
type('c', { el: note });
on = false; type('c'); on = true;
for (const key of ['Escape', 'ArrowUp', 'Tab', 'Enter', ' ']) type(key);
assert.equal(count(), '');
// a box over the page has all keys; an open menu those that walk on, and it follows a step back
box.classList.remove('hidden');
type('c'); type('Backspace');
box.classList.add('hidden');
const manager = new El('dialog');
manager.setAttribute('open', '');
document.body.append(manager);
type('c'); type('Backspace');
manager.remove();
assert.equal(count(), '');
menu.classList.remove('hidden');
for (const key of ['c', '1', '+', 'ArrowLeft', 'ArrowRight', 'Backspace']) type(key);
menu.classList.add('hidden');
assert.equal(count(), 'Backspace');
// a menu on a tab that is not shown is in nobody's way
document.querySelector('main').classList.add('hidden');
menu.classList.remove('hidden');
type('c', { el: document.body });
menu.classList.add('hidden');
document.querySelector('main').classList.remove('hidden');
assert.equal(count(), 'C');

// held down: a letter counts once, the cards and the line go by
assert.ok(type('c', { repeat: true }), '... and is not left to the browser either');
type('1', { repeat: true });
assert.equal(count(), '');
type('+', { repeat: true }); type('ArrowLeft', { repeat: true });
assert.equal(count(), '+ ArrowLeft');

// pressed while a decision is read: it means the one after it
reading = true;
assert.ok(type('c') && type('1') && type('+'));
type('+', { repeat: true });
assert.equal(count(), '', 'the decision they mean is not there yet');
type('ArrowLeft');
assert.equal(count(), '', 'and a step back takes back what was pressed before it');
reading = false;
walk.ready();
assert.equal(count(), 'C 1 + ArrowLeft');
// (not for ever: this many are a cat on the keyboard)
reading = true;
for (let i = 0; i < 20; i++) type('c');
reading = false;
walk.ready();
assert.equal(count(), 'C C C C C C C C');
// a step along the line is known without it
reading = true;
type('ArrowLeft'); type('Backspace'); type('ArrowRight');
assert.equal(count(), 'ArrowLeft Backspace ArrowRight');
type('ArrowLeft', { repeat: true });
assert.equal(count(), '', 'held down it goes as fast as the answers come');
// another spot, or the read failed; another tab was opened meanwhile
type('c'); walk.forget(); reading = false; walk.ready();
assert.equal(count(), '');
reading = true; type('c'); on = false; reading = false; walk.ready(); on = true; walk.ready();
assert.equal(count(), '');
// (the drawing broke off, so nobody said that it was ready)
reading = true; type('c'); reading = false; type('f');
assert.equal(count(), 'C F');
on = false; // from here on Browse has the keys

// ------------------------------------------------- Browse, with its page --
const web = f => readFileSync(new URL(`../web/${f}`, import.meta.url), 'utf8');
document.body.innerHTML = web('index.html').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$|<script[\s\S]*?<\/script>/g, '');
const { Browser } = await import('../web/js/browse.js');

// The players check or bet in turn; after a bet the others fold, call or raise. When all have acted a card comes.
const HELD = ['AhKh', 'AdKd', 'QdQc'].map(t => [t.slice(0, 2), t.slice(2)].map(cardFromString));
let open, slow = null, asked = [], failing = false;
const opens = (players, more = {}) => { open = { players, dead: [], ...more }; setSpotPlayers(players); };
const FIRST = [{ kind: 'check', label: 'Check' }, { kind: 'bet', label: 'Bet 30 (50%)', amount: 30 }, { kind: 'bet', label: 'Bet 60 (100%)', amount: 60 }];
const FACING = [{ kind: 'fold', label: 'Fold' }, { kind: 'call', label: 'Call' }, { kind: 'raise', label: 'All-in 100', amount: 100 }];
function decision(path) {
  const board = ['7s', '5d', '2c'], history = [];
  let acted = 0, facing = false, over = false;
  const box = step => {
    if (over) return { kind: 'terminal', street: board.length - 3, pot: 60, stack: 0, actions: [], chosen: null };
    if (acted === open.players) return { kind: 'card', street: board.length - 2, pot: 60, stack: 0, actions: [], chosen: null, card: step?.card ?? null };
    return { kind: 'action', street: board.length - 3, player: acted, pot: 60, stack: 100, actions: facing ? FACING : FIRST, chosen: step?.index ?? null };
  };
  for (const step of path) {
    const here = box(step);
    if (here.kind !== step.type) throw new Error(`no ${step.type} here`);
    if (step.card) {
      if (board.includes(step.card) || open.dead.includes(step.card)) throw new Error(`${step.card} cannot come`);
      board.push(step.card);
      [acted, facing] = [0, false];
    } else {
      if (!here.actions[step.index]) throw new Error('no such action');
      if (here.actions[step.index].kind === 'bet') facing = true;
      acted++;
      over = acted === open.players && board.length === 5;
    }
    history.push(here);
  }
  const now = box();
  history.push(now);
  const hands = p => HELD.map(([c1, c2]) => ({ c1, c2, weight: 1, reach: 1, valid: 1, eq: 0.5, ev: 30, strategy: p === now.player ? now.actions.map(() => 1 / now.actions.length) : null }));
  return {
    node_type: { action: 'action', card: 'chance', terminal: 'terminal_showdown' }[now.kind], street: now.street, player: now.player ?? null, board, dead: open.dead,
    pot: 60, put: Array(open.players).fill(0), actions: now.actions, drill: true, history, locked: false,
    available_cards: now.kind === 'card' ? [...'shdc'].flatMap(s => [...'23456789TJQKA'].map(r => r + s)).filter(c => !board.includes(c) && !open.dead.includes(c)) : null,
    players: Array.from({ length: open.players }, (_, p) => ({ hands: hands(p) })),
  };
}
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).replace(/^\/api\/(mw4?\/)?/, ''), body = opt.body ? JSON.parse(opt.body) : {};
  if (what === 'version') return reply(200, { version: '1', server_level: 99 });
  if (what === 'node') {
    asked.push(body.path);
    const failed = failing;
    await slow;
    if (failed) return reply(500, 'no answer');
    return reply(200, decision(body.path));
  }
  if (what === 'locks') return reply(200, []);
  if (what === 'locks/history') return reply(200, { undo: ['Lock BB root'], redo: [], profile_players: [], locked_nodes: 0 });
  return reply(404, 'none');
};
// the elements app.js gives it
const app = web('js/app.js'), from = app.indexOf('new Browser({');
const els = Object.fromEntries([...app.slice(from, app.indexOf('}, {', from)).matchAll(/(\w+): \$\('([^']+)'\)/g)].map(m => [m[1], document.getElementById(m[2])]));
delete els.eqCanvas; // (there is nothing to draw on here)
const errors = [], tab = document.getElementById('view-browse');
const b = new Browser(els, { onError: e => errors.push(e.message) });
tab.classList.add('active');
await wait(5);

/** The next decision is not there until what this gives is called. */
const slowly = () => { let there; slow = new Promise(done => { there = done; }); return async () => { slow = null; there(); await wait(5); }; };
const key = async (k, more) => { const taken = type(k, { el: document.body, ...more }); await wait(5); return taken; };
const keys = async (...list) => { for (const k of list) await key(k); };
/** A line as "0 1 Kc 0": the actions by number and the cards. */
const text = path => path.map(s => s.card || s.index).join(' ');
const steps = line => line.split(' ').filter(Boolean).map(x => (/^\d+$/.test(x) ? go(+x) : deal(x)));
const at = () => text(b.path), line = () => text(b.line);
/** What is on the page is one decision: the chart, the strip above it and what the next key goes by. */
const whole = () => {
  assert.deepEqual([b.viewPath, b.loadingNode], [b.path, false]);
  assert.deepEqual(b.view, JSON.parse(JSON.stringify(decision(b.path))));
  assert.deepEqual(b.lineHistory.map(h => h.card ?? h.chosen), JSON.parse(JSON.stringify(decision(b.line))).history.map(h => h.card ?? h.chosen));
};
const begin = async (players, more) => { opens(players, more); b.reset(); await b.refresh(); asked = []; };
const tiles = () => els.actionList.querySelectorAll('.act-tile'), arrow = k => tiles()[k].querySelector('.at-go');

for (const players of [2, 3, 4]) {
  await begin(players);
  // each action shows its key, and says it where the pointer rests
  assert.deepEqual(tiles().map(t => t.querySelector('.at-go kbd').textContent), ['C', '1', '2']);
  assert.match(tiles()[1].dataset.tip, /The arrow, or the key 1, goes to what happens after it\.$/);
  assert.match(arrow(1).dataset.tip, /^Go to what happens after Bet 30\. Its key is 1\.$/);

  // all check, the turn, one bets; back along it and on again
  await keys(...Array(players).fill('c'));
  const checks = Array(players).fill(0).join(' ');
  assert.equal(at(), checks);
  assert.equal(await key('c'), false, 'a card is to come here');
  await key('+');
  assert.equal(at(), `${checks} 2s`, 'none was picked yet');
  await keys('1', 'f');
  assert.equal(at(), `${checks} 2s 1 0`);
  whole();
  await keys('ArrowLeft', 'Backspace');
  assert.deepEqual([at(), line()], [`${checks} 2s`, `${checks} 2s 1 0`]);
  await key('ArrowRight');
  assert.equal(at(), `${checks} 2s 1`);
  assert.equal(await key('r'), false, 'nothing here has the key R');
  await key('a');
  assert.equal(at(), `${checks} 2s 1 2`, 'all in');
  assert.equal(await key('ArrowRight'), false, 'the line ends here');
  await keys(...Array(players + 5).fill('ArrowLeft'));
  assert.deepEqual([at(), line()], ['', `${checks} 2s 1 2`]);
  assert.equal(await key('Backspace'), false);
  whole();

  // another card under the same line, with one look at the server for each
  await b.navigate(steps(`${checks} 2s 1`));
  asked = [];
  await key('+');
  assert.deepEqual([at(), line(), asked.length], [`${checks} 3s 1`, `${checks} 3s 1 2`, 1]);
  whole();
  await keys('+', '+', '+');
  assert.equal(at(), `${checks} 6s 1`);
  await key('+');
  assert.equal(at(), `${checks} 8s 1`, 'the 7 is on the board');
  await key('-');
  assert.equal(at(), `${checks} 6s 1`);
  whole();
  assert.deepEqual(errors, []);

  // on the flop there is no card to change
  await b.navigate([]);
  assert.equal(await key('+'), false);

  // a card picked with the mouse keeps the line behind it too, also when a step clicked just before is on its way
  await b.navigate(steps(checks));
  const there = slowly(), card = text => els.cardPicker.querySelectorAll('.pick').find(x => x.textContent === text);
  b.navigate([]);
  card('K♥').click();
  await there();
  assert.deepEqual([at(), line().slice(0, checks.length + 5)], [`${checks} Kh`, `${checks} Kh 1`]);
  whole();
}

{
  // four players can have dead cards: they are not dealt
  await begin(4, { dead: ['3s', '4s'] });
  await b.navigate(steps('0 0 0 0 2s 0'));
  await key('+');
  assert.equal(at(), '0 0 0 0 5s 0');
  await key('-');
  assert.equal(at(), '0 0 0 0 2s 0');
  // every other card comes by once
  const seen = new Set();
  while (!seen.has(b.path[4].card)) { seen.add(b.path[4].card); await key('+'); }
  assert.equal(seen.size, 47);
  assert.deepEqual(errors, [], 'the server has them all');
}
{
  // the river: + and - change that one, not the turn, and leave the turn's card out
  await begin(2);
  await b.navigate(steps('0 0 9h 0 0 8h 0'));
  await key('+');
  assert.equal(at(), '0 0 9h 0 0 Th 0');
  // a turn that is the river of the line: the river has to be picked again
  await b.viewDepth(4);
  await key('+');
  assert.deepEqual([at(), line()], ['0 0 Th 0', '0 0 Th 0 0']);
  whole();
  assert.equal(b.lineHistory.at(-1).card, null);
  // the tip says which card the keys change: the one to come here, else the last one that came
  const keyTips = () => els.history.querySelectorAll('.hist-seg').map(box => box.dataset.tip || '').filter(tip => /pick .*card/i.test(tip)).map(tip => tip.includes('+'));
  assert.deepEqual(keyTips(), [true, false]);
  await b.navigate(steps('0 0 9h 0 0 8h 0'));
  assert.deepEqual(keyTips(), [false, true]);
  await b.viewDepth(5);
  assert.deepEqual(keyTips(), [false, true]);
  await b.viewDepth(4);
  assert.deepEqual(keyTips(), [true, false]);
  // before the card is dealt it is the next one after the card of the line, and none that is on the flop
  await b.navigate(steps('0 0 Ad 0'));
  await b.viewDepth(2);
  await key('+');
  assert.deepEqual([at(), line()], ['0 0 3c', '0 0 3c 0']);
  // at the end of the hand too
  await b.navigate(steps('0 0 9h 0 0 8h 0 0'));
  assert.equal(b.view.node_type, 'terminal_showdown');
  await key('-');
  assert.equal(at(), '0 0 9h 0 0 7h 0 0');
}
{
  // a click on a TURN or RIVER box opens the deck under it, and a card picked there keeps the line and the decision on screen
  const errors0 = errors.length, went = [];
  const box = i => els.history.querySelectorAll('.hist-deal')[i], deck = () => document.querySelector('#hist-deck');
  const pick = text => deck().querySelectorAll('.pick').find(x => x.textContent === text);
  const settle = async what => { await what; await wait(20); };
  b.onStreetReport = path => went.push(text(path));
  await begin(4, { dead: ['3s'] });
  await b.navigate(steps('0 0 0 0 9h 0 0 0 0 8h 0 1'));
  await b.viewDepth(11);
  const tip = box(0).dataset.tip;
  box(0).click();
  assert.deepEqual([at(), deck().querySelectorAll('.pick.on').map(x => x.textContent)], ['0 0 0 0 9h 0 0 0 0 8h 0', ['9♥']], 'it goes nowhere by itself');
  assert.equal(box(0).dataset.tip, '', 'no tip over the deck');
  const greyed = () => deck().querySelectorAll('.pick').filter(x => x.disabled).map(x => x.textContent).sort();
  assert.deepEqual(greyed(), ['2♣', '3♠', '5♦', '7♠'], 'the flop and the dead card');
  assert.ok(b.handsFull(), 'the numbers of a solve that goes on wait for it');
  box(0).click();
  assert.deepEqual([deck(), box(0).dataset.tip], [null, tip], 'a second click closes it');
  box(0).click();
  box(1).click();
  assert.deepEqual([document.querySelectorAll('#hist-deck').length, greyed()], [1, ['2♣', '3♠', '5♦', '7♠', '9♥']], 'the river has the turn card too');
  await settle(pick('Q♥').click());
  assert.deepEqual([at(), line(), deck()], ['0 0 0 0 9h 0 0 0 0 Qh 0', '0 0 0 0 9h 0 0 0 0 Qh 0 1', null]);
  whole();
  // Escape and a click elsewhere close it and do nothing else
  b.selectedCell = [0, 1];
  box(0).click();
  await key('Escape');
  assert.deepEqual([deck(), b.selectedCell], [null, [0, 1]]);
  box(0).click();
  els.matrix.click();
  assert.equal(deck(), null);
  // a step clicked just before is still on its way: the card goes into the line on screen
  const there = slowly();
  b.navigate(steps('1'));
  box(1).click();
  pick('K♥').click();
  await there();
  assert.equal(at(), '0 0 0 0 9h 0 0 0 0 Kh 0');
  whole();
  // what only the deal has: the report (none for four players) and the way there, where the panel has both
  const foot = () => deck().querySelectorAll('.hist-deck-foot button');
  box(1).click();
  assert.deepEqual(foot().map(x => [x.textContent, x.disabled]), [['RIVER REPORT', true], ['BEFORE THE RIVER', false]]);
  await settle(foot()[1].click());
  assert.deepEqual([at(), deck()], ['0 0 0 0 9h 0 0 0 0', null]);
  box(1).click();
  assert.equal(foot().length, 0);
  await settle(pick('J♥').click());
  assert.equal(at(), '0 0 0 0 9h 0 0 0 0 Jh');
  await begin(2);
  await b.navigate(steps('0 0 9h 0'));
  box(0).click();
  foot()[0].click();
  assert.deepEqual(went, ['0 0']);
  b.closeDeck();
  assert.equal(errors.length, errors0);
}
{
  // the same decision on another card: whose hands are shown and which action's stay as they are, not at another decision
  await begin(2);
  await b.navigate(steps('0 0 9h 0'));
  b.player = 0;
  b.actionFilter = 1;
  b.selectedCell = [0, 1];
  await key('+');
  assert.deepEqual([at(), b.player, b.actionFilter, b.selectedCell], ['0 0 Th 0', 0, 1, [0, 1]]);
  await key('Backspace');
  assert.deepEqual([b.player, b.actionFilter], [0, null]);
  b.player = 1;
  await key('c');
  await key('Backspace');
  assert.equal(b.player, 0);
}
{
  // two clicks on the arrow of an action are one step, and what stands under the actions is about the decision on screen
  await begin(2);
  let there = slowly();
  arrow(0).click();
  arrow(0).click();
  assert.equal(at(), '0');
  await there();
  whole();
  const went = [];
  b.onDrill = path => went.push(text(path));
  b.onStreetReport = path => went.push(text(path));
  there = slowly();
  b.navigate([]);
  b.renderActions(); // (drawn again meanwhile: HANDS OF, a filter)
  els.actionList.querySelector('.drill-here').click();
  await there();
  await b.navigate(steps('0 0'));
  there = slowly();
  b.navigate([]);
  b.renderActions();
  els.actionList.querySelectorAll('button').find(x => x.textContent === 'TURN REPORT').click();
  await there();
  assert.deepEqual(went, ['0', '0 0']);
}
{
  // keys pressed while the next decision is read are not lost and not counted twice
  await begin(2);
  let there = slowly();
  for (const k of ['c', 'c']) type(k, { el: document.body });
  assert.equal(at(), '0', 'the second one means the next decision');
  await there();
  assert.equal(at(), '0 0');
  whole();
  // steps along the line do not wait for it
  await b.navigate(steps('0 0 9h 0 0 8h 0'));
  there = slowly();
  asked = [];
  for (const k of ['Backspace', 'ArrowLeft', 'ArrowLeft', 'ArrowRight']) type(k, { el: document.body });
  assert.deepEqual([at(), asked.length], ['0 0 9h 0 0', 4]);
  await there();
  whole();
  // an action that is not on the line is on its way: nothing comes after it yet, and a step back is the decision it was taken at
  await b.navigate(steps('0 0 9h'));
  assert.equal(line(), '0 0 9h 0 0 8h 0');
  there = slowly();
  type('1', { el: document.body });
  assert.equal(type('ArrowRight', { el: document.body }), false);
  assert.equal(at(), '0 0 9h 1');
  type('ArrowLeft', { el: document.body });
  await there();
  assert.deepEqual([at(), line()], ['0 0 9h', '0 0 9h 0 0 8h 0']);
  whole();
}
{
  // the numbers are read again by themselves while a solve runs (`still`): a key pressed meanwhile counts once
  await begin(2);
  let there = slowly();
  const still = b.refresh({ still: true });
  await wait(5);
  type('c', { el: document.body });
  assert.equal(at(), '0');
  await there();
  await still;
  assert.equal(at(), '0');
  whole();
  assert.deepEqual(asked.map(text), ['', '0']);
  // ... and one that waits is not pressed by it a second time
  there = slowly();
  for (const k of ['c', '+']) type(k, { el: document.body });
  assert.equal(b.handsFull(), true, 'so nothing is read again now');
  await there();
  assert.equal(at(), '0 0 2s');
}
{
  // another spot is opened (here or in a second window) while keys wait: they meant the one before
  await begin(2);
  const there = slowly();
  for (const k of ['c', 'c', '1']) type(k, { el: document.body });
  opens(3);
  b.reset();
  assert.equal(type('c', { el: document.body }), false, 'nothing is on screen yet');
  b.refresh();
  await there();
  assert.deepEqual([at(), b.view.players.length], ['', 3]);
  whole();
}
{
  // a step that fails takes what was pressed after it along
  await begin(2);
  await b.navigate([go(0)]);
  failing = true;
  const there = slowly();
  for (const k of ['c', 'c', '1']) type(k, { el: document.body });
  failing = false;
  await there();
  assert.equal(at(), '');
  assert.match(errors.splice(0).join(), /no answer/);
  whole();
}
{
  // a click on a hand focuses it, but the arrows go along the line until the keyboard is used on the grid
  await begin(2);
  await b.navigate(steps('0 0 9h 0'));
  const cell = els.matrix.querySelectorAll('.cell')[14];
  cell.focus();
  await key('ArrowLeft', { el: cell });
  assert.deepEqual([at(), document.activeElement === cell], ['0 0 9h', true]);
  await key('ArrowDown', { el: cell });
  assert.equal(document.activeElement === els.matrix.querySelectorAll('.cell')[27], true);
  await key('ArrowRight', { el: document.activeElement });
  assert.equal(document.activeElement === els.matrix.querySelectorAll('.cell')[28], true);
  assert.equal(at(), '0 0 9h', 'the ring says who has the arrows');
  await key('ArrowRight', { el: document.body });
  assert.equal(at(), '0 0 9h 0');
}
{
  // not on another tab; and Ctrl+Z is a lock undone, with other letters turned on too, not a step
  tab.classList.remove('active');
  assert.equal(await key('Backspace'), false);
  tab.classList.add('active');
  const undone = [];
  b.stepLockHistory = what => undone.push(what);
  for (const more of [{ key: 'z', code: 'KeyZ' }, { key: 'ㅋ', code: 'KeyZ' }, { key: 'я', code: 'KeyZ', shiftKey: true }, { key: 'y', code: 'KeyY' }]) {
    await key(more.key, { ctrlKey: true, ...more });
  }
  assert.deepEqual(undone, ['undo', 'undo', 'redo', 'redo']);
  assert.equal(at(), '0 0 9h 0');
}
assert.deepEqual(errors, []);
tab.classList.remove('active');

// ------------------- the pages that had keys before, with other letters on --
{
  // Practice: a decision of the open solve, check or bet
  const { initPractice } = await import('../web/js/practice.js');
  const el = document.getElementById('practice'), kept = [];
  const decision = { street: 0, path: [], board: ['7s', '5d', '2c'], actions: FIRST, freqs: [0.5, 0.3, 0.2], evs: [10, 9, 8], pot: 60 };
  const answers = {
    version: { version: '1', server_level: 99 },
    status: { tree: {}, state: 'done', iteration: 9, spot_request: { positions: ['BB', 'BTN'], board: '7s5d2c', effective_stack: 100 } },
    'practice/deal': { solve: 1, hero: 0, cards: ['KsQs', 'AhJh'], stack: 100, start: 60, history: [{ kind: 'action', street: 0, player: 0, chosen: null, actions: FIRST }], decision },
    'practice/act': { end: { kind: 'fold', who: 1, winner: 0 }, history: [] },
  };
  globalThis.fetch = async (url, opt = {}) => {
    const what = String(url).replace(/^\/api\//, '');
    if (opt.method === 'POST') kept.push([what, JSON.parse(opt.body)]);
    return answers[what] ? reply(200, answers[what]) : reply(404, 'none');
  };
  setSpotPlayers(2);
  el.closest('.view').classList.add('active');
  const page = initPractice({ el, toast: text => assert.fail(text), openInMyHands() {}, openLine() {}, goTab() {} });
  await page.drill([], answers['practice/deal'].history, 1);
  await wait(20);
  const answered = () => kept.filter(([what]) => what === 'practice/act').map(([, body]) => body.chosen);
  await key('ㄹ', { code: 'KeyF' });
  assert.deepEqual(answered(), [], 'nobody can fold here');
  await key('ㅊ', { code: 'KeyC' });
  assert.deepEqual(answered(), [0]);
  el.closest('.view').classList.remove('active');
}
{
  // a live hand: your cards by name, then a letter for what each player did
  const { initLivePage } = await import('../web/js/live_page.js');
  const { FIRST_GAME, newDraft, setHero } = await import('../web/js/live_hand.js');
  const root = new El('section');
  document.body.append(root);
  localStorage.setItem('gtopen-live-hand', JSON.stringify({ d: setHero(newDraft(FIRST_GAME), 0), unit: '$', session: null, title: 'x' }));
  initLivePage({ root, save() {}, sessions: () => [], status: () => ({ ok: true, text: '', html: '' }), dayText: x => x, close() {} }).open();
  const draft = () => JSON.parse(localStorage.getItem('gtopen-live-hand')).d;
  for (const [k, code] of [['л', 'KeyK'], ['ы', 'KeyS'], ['й', 'KeyQ'], ['ы', 'KeyS']]) await key(k, { code });
  assert.deepEqual(draft().cards, ['Ks', 'Qs']);
  await key('а', { code: 'KeyF' });
  assert.deepEqual(draft().events.map(x => x.a), ['fold']);
  // an amount starts with what the keyboard writes, as the box takes the rest of it
  const amount = () => root.querySelector('[data-l="amount"] input').value;
  await key('$', { code: 'Digit4', shiftKey: true });
  await key('&', { code: 'Digit1' });
  assert.equal(amount() || '', '');
  await key('2', { code: 'Digit2' });
  assert.equal(amount(), '2');
}

console.log('line keys: ok');
process.exit(0);
