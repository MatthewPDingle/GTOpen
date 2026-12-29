// Browse's RUNOUTS tab: one hand on every turn and river to come (web/js/hand_runouts.js, the hooks in browse.js).
// The real page and the real Browse, only the server is made up. node tools/test_hand_runouts.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { El, reply, wait, until, words } from './mini_dom.mjs';
import { Browser } from '../web/js/browse.js';
import { runoutMapShows, lineColors, heatColor, lineStreets, runoutPath } from '../web/js/hand_runouts.js';

// ----- where there is a map -----
const at = (street, node_type = 'action', players = 2) => ({ street, node_type, players: Array(players).fill({}) });
assert.ok(runoutMapShows(at(0), 64) && runoutMapShows(at(1), 65));
assert.ok(runoutMapShows(at(1, 'chance'), 64) && runoutMapShows(at(2, 'chance'), 64), 'the river is still to come there');
assert.ok(!runoutMapShows(at(2), 64), 'the river is out');
assert.ok(!runoutMapShows(at(1, 'terminal_fold'), 64));
assert.ok(!runoutMapShows(at(0, 'action', 3), 64) && !runoutMapShows(at(0, 'action', 4), 64), 'two players only');
assert.ok(!runoutMapShows(at(0), 58) && !runoutMapShows(at(0), 0) && !runoutMapShows(at(0), null), 'an older server has none');
assert.ok(!runoutMapShows(null, 64));

// ----- a line, and where a click on it goes -----
const [CALLED, FOLDED, ALLIN] = [
  { label: 'Bet 50% · Call | Check · Check | Bet 75% · Fold', kind: 'bet', runouts: 7, steps: [1, 1, null, 0, 0, null, 1, 0] },
  { label: 'Check · Bet 50% · Fold', kind: 'fold', runouts: 4, steps: [0, 1, 0] },
  { label: 'Bet 50% · Raise 12 · All-in · Call', kind: 'allin', runouts: 1, steps: [1, 2, 3, 1, null, null] },
];
const root = { path: [], player: 0, street: 0, actor: 0 };
const said = (line, spot) => lineStreets(line, spot).map(s => `${s.street}: ${s.words.map(w => (w.own ? w.text.toUpperCase() : w.text)).join(', ')}`);
assert.deepEqual(said(CALLED, root), ['0: BET 50%, Call', '1: CHECK, Check', '2: BET 75%, Fold'], 'the first player opens every street');
assert.deepEqual(said(CALLED, { ...root, player: 1 }), ['0: Bet 50%, CALL', '1: Check, CHECK', '2: Bet 75%, FOLD']);
assert.deepEqual(said({ label: 'Bet 75% · Call', steps: [null, null, 1, 1] }, { ...root, actor: null }), ['2: BET 75%, Call'], 'cards alone, then the river');

const act = index => ({ type: 'action', index }), dealt = card => ({ type: 'card', card });
const TO_RIVER = [act(1), act(1), dealt('As'), act(0), act(0), dealt('Ac')];
assert.deepEqual(runoutPath(CALLED, root, ['As', 'Ac']), TO_RIVER, 'to the bet on the river');
assert.deepEqual(runoutPath(CALLED, { ...root, player: 1 }, ['As', 'Ac']), [...TO_RIVER, act(1)], 'the other player answers it');
assert.deepEqual(runoutPath(FOLDED, root, ['As', 'Ac']), [act(0), act(1)], 'to the fold');
assert.deepEqual(runoutPath(ALLIN, root, ['As', 'Ac']), [act(1), act(2), act(3), act(1), dealt('As'), dealt('Ac')], 'nothing to decide after the cards: all of them');
assert.deepEqual(runoutPath({ steps: [null, 0, 1] }, { path: [act(0), act(0)], player: 1, actor: null }, ['7d']), [act(0), act(0), dealt('7d'), act(0)], 'on from where Browse is');

// ----- colours -----
const kinds = (...ks) => lineColors(ks.map(kind => ({ kind })));
assert.equal(new Set(kinds('check', 'check', 'check', 'bet', 'bet', 'call', 'fold', 'raise')).size, 8, 'eight lines, eight colours');
assert.deepEqual(kinds('fold', 'bet'), ['#4a78c8', '#c24345'], 'fold and bet as Browse paints them');
const many = kinds(...Array(12).fill('bet'));
assert.equal(new Set(many).size, 5, 'when the shades run out the rest share one');
assert.equal(new Set(many.slice(4)).size, 1);
assert.notEqual(heatColor(1, 1, 5), heatColor(5, 1, 5));
assert.equal(heatColor(3, 3, 3), heatColor(7, 7, 7), 'one amount everywhere is no division by zero');

// ----- the page -----
const code = c => '23456789TJQKA'.indexOf(c[0]) * 4 + 'cdhs'.indexOf(c[1]);
const held = (name, reach) => ({ c1: code(name.slice(0, 2)), c2: code(name.slice(2)), reach, valid: 1, ev: 1, eq: 0.5, strategy: [0.5, 0.5] });
const ACTIONS = [{ kind: 'check', label: 'Check', amount: 0 }, { kind: 'bet', label: 'Bet 5 (50%)', amount: 5 }];
const node = (street, more = {}) => ({
  node_type: 'action', player: 0, street, board: ['Qh', '8d', '3c', '2s', '2d'].slice(0, 3 + street), pot: 10, put: [5, 5], ev_valid: true, actions: ACTIONS, history: [],
  // AcKc is not in the range, AdKd hardly gets here
  players: [{ hands: [held('AcKc', 0), held('AdKd', 0.001), held('AhKh', 1), held('AsKs', 1)] }, { hands: [held('JsJc', 1)] }], ...more,
});
/** Four cards that can come. Rows are turns: the first line on seven runouts, the fold on four, all in on one. */
const _ = null;
const map = (hand = 'AhKh', more = {}) => {
  const line_idx = [_, 0, 0, 0, 0, _, 0, 0, 1, 1, _, 0, 2, 1, 1, _];
  const each = f => line_idx.map((l, k) => (l == null ? null : f(k)));
  return {
    board: ['Qh', '8d', '3c'], hand, player: 0, streets_left: 2, cards: ['As', 'Ac', '7s', '7d'], starting_put: 5, pot: 10, reach_prob: 1, legend: [CALLED, FOLDED, ALLIN],
    line_idx, line_prob: each(k => k / 100), river_prob: each(() => 0.25), added_put_in: each(k => k * 2), put_in: each(k => 5 + k * 2), ...more,
  };
};

const server = {};
globalThis.fetch = async (url, opt = {}) => {
  const what = String(url).replace(/^.*\/api\//, ''), body = opt.body ? JSON.parse(opt.body) : null;
  if (what === 'version') return reply(200, { server_level: server.level });
  if (what === 'node') return reply(200, server.node(body.path));
  if (what === 'locks') return reply(200, []);
  if (what === 'locks/list') return reply(200, { locks: [], profile: [0, 0] });
  if (what === 'locks/history') return reply(200, { undo: [], redo: [] });
  if (what === 'hand_runouts') { server.asked.push(body); return server.answer(body, server.asked.length); }
  return reply(200, {});
};
const HTML = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8').replace(/<script[\s\S]*?<\/script>/g, '').replace(/^[\s\S]*<body[^>]*>|<\/body>[\s\S]*$/g, '');
const $ = sel => document.querySelector(sel), $$ = sel => document.querySelectorAll(sel);
const shown = () => $('.htab[data-v="runouts"]').style.display !== 'none';
const active = () => $('.htab.active').dataset.v;
const cells = () => $$('#hands-content .hr-c');
const paints = () => cells().map(c => c.style.backgroundColor);
const settled = b => until('a map or a word about it', () => b.runouts.el && !b.runouts.el.classList.contains('busy'));

/** Browse on a new page. `over`: what the server does differently. */
async function open(over = {}) {
  Object.assign(server, { level: 64, node: () => node(0), answer: body => reply(200, map(body.hand)), asked: [] }, over);
  document.body.innerHTML = HTML;
  const id = x => document.getElementById(x);
  const b = new Browser({
    matrix: id('browse-matrix'), legend: id('matrix-legend'), history: id('history-bar'), histLeft: id('hist-left'), histRight: id('hist-right'), pot: id('browse-pot'),
    actionList: id('action-list'), actionsTitle: id('actions-title'), cardPicker: id('card-picker'), handsContent: id('hands-content'), handsLabel: id('hands-label'),
    handsTabs: $('.hands-tabs'), eqCanvas: id('equity-chart'), eqStats: id('eqchart-stats'), segPlayer: id('seg-player'), segMode: id('seg-mode'),
  }, { onError: e => { throw e; }, currentSpot: () => null });
  await until('the server has said what it can do', () => b.serverLevel != null);
  await b.refresh();
  return b;
}
/** ... with AKs pinned and the tab opened, as a user does it. */
async function openMap(over) {
  const b = await open(over);
  b.selectCell(0, 1);
  await $('.htab[data-v="runouts"]').click();
  await settled(b);
  return b;
}

// ----- the tab is there for a pinned hand while a card can still come, and asks for nothing until it is opened -----
let b = await open();
assert.ok(!shown(), 'no hand is pinned: Browse is as it was');
b.selectCell(0, 1);
assert.ok(shown());
assert.equal(active(), 'hands');
assert.equal(server.asked.length, 0);
b.selectCell(0, 1);
assert.ok(!shown(), 'the hand is let go');
for (const [why, over] of [
  ['an older server', { level: 63 }], ['the river is out', { node: () => node(2) }], ['the hand is over', { node: () => node(1, { node_type: 'terminal_fold', player: null, actions: [] }) }],
  ['three players', { node: () => node(0, { players: [0, 1, 2].map(() => node(0).players[0]), put: [5, 5, 5], live: [true, true, true] }) }],
  ['four players', { node: () => node(0, { players: [0, 1, 2, 3].map(() => node(0).players[0]), put: [5, 5, 5, 5], live: [true, true, true, true] }) }],
]) {
  b = await open(over);
  b.selectCell(0, 1);
  assert.ok(!shown(), why);
  assert.equal($$('.hand-tile[data-combo]').length, 0, `${why}: a tile leads nowhere`);
  b.handsTab = 'runouts';
  b.renderHandsPanel();
  assert.equal(active(), 'hands', `${why}: the tiles instead`);
  assert.equal(server.asked.length, 0, why);
}

// ----- the map of a pinned hand -----
b = await openMap();
assert.deepEqual(server.asked, [{ path: [], player: 0, hand: 'AhKh' }], 'the first combo that really gets here');
assert.deepEqual($$('.hr-combos button').map(c => [c.dataset.combo, c.className.trim()]), [['AdKd', 'faint'], ['AhKh', 'on'], ['AsKs', '']], 'the combos of the range');
assert.equal(cells().length, 16);
assert.deepEqual(cells().filter(c => c.classList.contains('x')).map(c => cells().indexOf(c)), [0, 5, 10, 15], 'no card comes twice');
const [BET, FOLD, IN] = lineColors([CALLED, FOLDED, ALLIN]);
assert.deepEqual(paints(), [undefined, BET, BET, BET, BET, undefined, BET, BET, FOLD, FOLD, undefined, BET, IN, FOLD, FOLD, undefined]);
assert.deepEqual($$('.hr-line').map(words), ['Flop Turn River runouts', 'Bet 50% · Call Check · Check Bet 75% · Fold 58%', 'Check · Bet 50% · Fold 33%', 'Bet 50% · Raise 12 · All-in · Call 8.3%']);
assert.equal(words($('.hr-key p')), 'If the other player does not fold before the river:', 'what the lines leave out is said beside them');
assert.deepEqual($$('.hr-line b').map(e => e.textContent), ['Bet 50%', 'Check', 'Bet 75%', 'Check', 'Fold', 'Bet 50%', 'All-in'], "the hand's own actions stand out");
// pointing at a line of the key leaves only its runouts bright
await $('.hr-line[data-line="1"]').fire('mouseover');
assert.deepEqual(cells().flatMap((c, k) => (c.dataset.at != null && !c.classList.contains('off') ? [k] : [])), [8, 9, 13, 14]);
await b.runouts.el.fire('mouseleave');
assert.ok(!cells().some(c => c.classList.contains('off')));
// going over the grid paints the panel again and again: the map stays as it is
const [cell] = cells();
b.hoverCell = [3, 3];
b.renderHandsPanel();
b.hoverCell = null;
b.renderHandsPanel();
assert.equal(cells()[0], cell);
assert.equal(server.asked.length, 1);

// ----- the second view: chips -----
await $('.hr-top [data-show="chips"]').click();
assert.equal(server.asked.length, 1, 'the same answer has both');
assert.equal($('.hr-top .active').textContent, 'AMOUNT PUT IN');
assert.deepEqual([paints()[1], paints()[14]], [heatColor(2, 2, 28), heatColor(28, 2, 28)], 'from the least to the most');
assert.equal(new Set(paints().filter(Boolean)).size, 12);
assert.equal(words($('.hr-key')), '2.00 28.0 more from here on, on average');
await $('.hr-top [data-show="line"]').click();
assert.equal(paints()[1], BET);

// ----- what a runout says -----
await cells()[1].fire('mouseover');
assert.equal($('.hr-map').dataset.tip, ['Turn As, River Ac', 'Flop: Bet 50% · Call', 'Turn: Check · Check', 'River: Bet 75% · Fold',
  'This exact line: 1.0%', 'Gets to the river: 25%', 'Puts in from here on: 2.00', 'Has put in by the end: 7.00'].join('\n'));
assert.deepEqual($$('.hr-map .on').map(e => $('.hr-map').querySelectorAll('.hr-col, .hr-side').indexOf(e)), [2, 5], 'its turn and river are marked');
// the solve goes on and Browse reads again: the numbers change under a pointer that has not moved, and nothing fades
server.answer = body => reply(200, map(body.hand, { river_prob: map().line_idx.map(l => (l == null ? null : 0.5)) }));
await b.refresh();
assert.ok(!b.runouts.el.classList.contains('busy'));
await until('the newer numbers', () => /Gets to the river: 50%/.test($('.hr-map').dataset.tip));
assert.equal(server.asked.length, 2);
await cells()[0].fire('mouseover');
assert.equal($('.hr-map').dataset.tip, undefined, 'an empty cell says nothing');

// ----- another combo: the old map waits, faded, and an answer that comes late is not shown -----
const slow = {};
server.answer = body => (body.hand === 'AsKs' ? new Promise(done => { slow.done = () => done(reply(200, map('AsKs'))); slow.no = () => done(reply(400, { error: 'no' })); }) : reply(200, map(body.hand)));
await $('.hr-combos [data-combo="AsKs"]').click();
assert.equal($('.hr-combos .on').dataset.combo, 'AsKs');
assert.ok(b.runouts.el.classList.contains('busy') && cells().length === 16);
let went = null;
b.navigate = path => { went = path; };
await cells()[1].click();
await cells()[1].fire('mouseover');
assert.deepEqual([went, $('.hr-map').dataset.tip], [null, undefined], "the old map is another hand's: it neither leads nor tells");
await $('.hr-combos [data-combo="AhKh"]').click();
await settled(b);
slow.done();
await wait(20);
assert.deepEqual([b.runouts.data.hand, b.runouts.combo], ['AhKh', 'AhKh']);
// nor is a refusal that comes late
await $('.hr-combos [data-combo="AsKs"]').click();
await $('.hr-combos [data-combo="AhKh"]').click();
await settled(b);
slow.no();
await wait(20);
assert.deepEqual([b.runouts.data?.hand, words($('.hr-note'))], ['AhKh', '']);
// so it is when another spot is loaded meanwhile
await $('.hr-combos [data-combo="AsKs"]').click();
b.reset();
slow.done();
await wait(20);
assert.equal(b.runouts.data, null);
await $('.hr-top [data-show="chips"]').click(); // (left on the page until the new spot is read)

// ----- a click goes there, and the map is back on the way back -----
b = await openMap({ node: path => (path.filter(s => s.type === 'card').length === 2 ? node(2) : node(0)) });
await cells()[1].click();
await until('the river', () => b.view.street === 2);
assert.deepEqual(b.path, TO_RIVER);
assert.deepEqual([shown(), active()], [false, 'hands']);
assert.deepEqual($$('.hand-tile.picked').length, 1, 'its tile is marked');
b.navigate([]);
await until('the map again', () => active() === 'runouts' && b.runouts.data);
assert.equal(b.runouts.combo, 'AhKh');
await cells()[8].click();
await until('the fold, and the map from there', () => server.asked.at(-1).path.length === 2);
await settled(b);
assert.deepEqual(b.path, [act(0), act(1)]);

// a tile of the HANDS list opens its own combo, at the press: the click never comes (the tiles are painted anew)
b = await open();
b.selectCell(0, 1);
assert.deepEqual($$('.hand-tile[data-combo]').map(t => t.dataset.combo), ['AdKd', 'AhKh', 'AsKs']);
await $('.hand-tile[data-combo="AsKs"] .hth').fire('mousedown', { button: 0 });
await settled(b);
assert.deepEqual([active(), server.asked.map(a => a.hand)], ['runouts', ['AsKs']]);
// a finger reads the numbers of a tile with a tap: only the hand's name leads on
b = await open();
b.selectCell(0, 1);
b.finger = true;
await $('.hand-tile[data-combo="AsKs"] [data-tip]').fire('mousedown', { button: 0 });
assert.deepEqual([active(), server.asked.length], ['hands', 0]);
await $('.hand-tile[data-combo="AsKs"] .hth').fire('mousedown', { button: 0 });
assert.equal(active(), 'runouts');
await settled(b);

// ----- other bet sizes on screen are another tree: no map of the loaded solve beside them -----
b = await openMap();
b.sizes = { id: 1, row: 0, path: [], name: 'BB bets 125%', line: [], lineHistory: null };
b.renderHandsPanel();
assert.deepEqual([shown(), active(), $$('.hand-tile[data-combo]').length], [false, 'hands', 0]);
b.sizes = null;
b.renderHandsPanel();
assert.deepEqual([shown(), active(), server.asked.length], [true, 'runouts', 1]);

// ----- a finger: the first tap tells, the second one goes -----
went = null;
b.navigate = path => { went = path; };
const tap = async cell => { await cell.fire('pointerdown', { pointerType: 'touch' }); await cell.click(); };
await tap(cells()[1]);
assert.match(words($('.hr-card')), /^Turn A ♠ , River A ♣ Flop Bet 50% · Call .* tap it again to go there$/);
assert.equal(went, null);
// compatibility mouseover after touch tap must not attach data-tip alongside .hr-card
await cells()[1].fire('mouseover');
assert.equal($('.hr-map').dataset.tip, undefined);
// nor may a mouse that is put back where it was take the card away
await b.runouts.el.fire('mouseleave');
assert.match(words($('.hr-card')), /^Turn A/);
await tap(cells()[2]);
assert.match(words($('.hr-card')), /River 7 ♠/);
await tap(cells()[2]);
assert.deepEqual(went?.at(-1), dealt('7s'));
// axis label sits outside .hr-scroll so horizontal scroll never clips it on phones
assert.equal($('.hr-scroll .hr-axes'), null);
assert.ok($('.hr-axes'));

// ----- the keys: one stop for Tab, arrows past the empty cells, Enter goes -----
const stops = () => cells().flatMap((c, k) => (c.tabIndex === 0 ? [k] : []));
assert.deepEqual(stops(), [1]);
b.runouts.letGo();
cells()[1].focus = () => {};
await cells()[1].fire('focusin');
assert.match(cells()[1].getAttribute('aria-label'), /^Turn As, River Ac\nFlop: Bet 50% · Call/);
for (const [key, to] of [['ArrowDown', 9], ['ArrowRight', 11], ['ArrowRight', 11], ['ArrowUp', 7], ['ArrowUp', 3], ['ArrowUp', 3], ['ArrowLeft', 2]]) {
  await cells()[stops()[0]].fire('keydown', { key });
  assert.deepEqual(stops(), [to], key);
}
went = null;
await cells()[2].fire('keydown', { key: 'Enter' });
assert.equal(went.length, 6);

// ----- one card to come: a strip -----
b = await openMap({ node: () => node(2, { node_type: 'chance', player: null, actions: [], board: ['Qh', '8d', '3c', '2s'] }), answer: () => reply(200, map('AhKh', {
  streets_left: 1, legend: [{ label: 'Check · Bet 75% · Call', kind: 'call', runouts: 3, steps: [null, 0, 1, 1] }, { label: 'Bet 75% · Call', kind: 'bet', runouts: 1, steps: [null, 1, 1] }],
  line_idx: [0, 0, 1, 0], line_prob: [1, 1, 1, 0.0004], river_prob: [1, 1, 1, 1], added_put_in: [1, 2, 3, 4], put_in: [6, 7, 8, 9],
})) });
assert.equal(cells().length, 4);
assert.equal($('.hr-key p'), null, 'only the river is left to play: no fold is left out');
assert.deepEqual($$('.hr-line').map(words), ['River runouts', 'Check · Bet 75% · Call 75%', 'Bet 75% · Call 25%']);
await cells()[3].fire('mouseover');
assert.match($('.hr-map').dataset.tip, /^River 7d\nRiver: Check · Bet 75% · Call\nThis exact line: <0.1%/);

// ----- nothing to show, and why -----
b = await openMap({ answer: () => reply(200, map('AhKh', { legend: [], line_idx: Array(16).fill(null), added_put_in: Array(16).fill(null) })) });
assert.match(words($('.hr-note')), /no hand left that gets here/);
assert.ok(b.runouts.el.classList.contains('bare'));
b = await openMap({ answer: () => reply(200, map('AhKh', { legend: [{ label: 'No more betting', kind: 'none', runouts: 12, steps: [null, null] }] })) });
assert.match(words($('.hr-note')), /^Nothing is left to decide/);
b = await openMap({ answer: () => reply(200, map('AhKh', { reach_prob: 0.002 })) });
assert.match(words($('.hr-note')), /gets here only 0.2% of the time/);
b.selectCell(0, 1);
b.selectCell(12, 12);
assert.equal(words($('.hr-note')), '22 is not in range here');
// switching between two out-of-range cells on the same node updates the hand label
b.selectCell(11, 11);
assert.equal(words($('.hr-note')), '33 is not in range here');
// live-solve refresh during an initial bare load keeps .busy set until data arrives
const holds = [];
b = await open({ answer: () => new Promise(done => { holds.push(() => done(reply(200, map('AhKh')))); }) });
b.selectCell(0, 1);
await $('.htab[data-v="runouts"]').click();
assert.ok(b.runouts.el.classList.contains('busy') && b.runouts.el.classList.contains('bare'));
await b.refresh({ still: true });
assert.ok(b.runouts.el.classList.contains('busy'), 'bare load stays busy across live refresh');
holds.forEach(fn => fn());
await settled(b);
assert.ok(!b.runouts.el.classList.contains('busy') && b.runouts.data);
// a refusal says why, and can be asked again
b = await openMap({ answer: (_body, times) => (times === 1 ? reply(400, { error: 'the solver is <b>busy</b>' }) : reply(200, map())) });
assert.match(words($('.hr-note')), /could not be worked out.* try again$/);
assert.equal($('.hr-note b'), null);
await $('[data-again]').click();
await settled(b);
assert.ok(cells().length === 16 && b.runouts.data && words($('.hr-note')) === '');

// ----- whatever the server writes is shown as words -----
const EVIL = '<img src=x onerror=alert(1)>';
b = await openMap({ answer: () => reply(200, map(EVIL, { cards: [`A${EVIL}`, 'Ac', '7s', '7d'], legend: [{ ...CALLED, label: CALLED.label.replaceAll('Call', EVIL) }, FOLDED, ALLIN] })) });
for (const k of [1, 4]) {
  await cells()[k].fire('mouseover');
  const tip = new El('div');
  tip.innerHTML = $('.hr-map').dataset.tipHtml;
  assert.equal(tip.querySelectorAll('img').length, 0);
  assert.ok(tip.textContent.includes(EVIL));
  b.runouts.tell(k);
}
assert.equal($$('#hands-content img').length, 0);
assert.ok($('.hr-key').textContent.includes(EVIL));

console.log('hand runouts: ok');
process.exit(0); // (Browse listens on)
