// A turn report (web/js/street_report_view.js) and a round of Practice (web/js/practice.js) while another spot is opened or
// the user moves on, run as they are against a small server made up here: what was read for one solve or decision is never
// kept or shown as another's.
// node tools/test_page_solves.mjs
import assert from 'node:assert/strict';
import { El, reply, until, wait, words } from './mini_dom.mjs';
import { cardFromString } from '../web/js/cards.js';
import { reportTimestamp } from '../web/js/report_labels.js';
import { THREE_WHY_LEVEL } from '../web/js/hand_panel.js';

let other = [];   // rejections nobody caught
process.on('unhandledRejection', e => other.push(e));

// ----- a small solve: the flop went check, check; the BB bets the turn or checks -----
const FLOP = ['7h', '2c', '2d'], TURN = ['Ks', '5d'];
const SPOT = { board: '7h2c2d', starting_pot: 10, effective_stack: 95, range_oop: 'AA', range_ip: 'KK', oop: [], ip: [], positions: ['BB', 'BTN'] };
const ELSE = { ...SPOT, board: 'AhKd5s', starting_pot: 22, effective_stack: 40, positions: ['SB', 'CO'] };
let open = SPOT, slow = 0, raises = false, ask = null;
const HELD = ['AsAc', 'QsQc', 'JsTs'].map(t => [t.slice(0, 2), t.slice(2)].map(cardFromString));
const CHECK = { kind: 'check', label: 'Check', amount: 0 }, FOLD = { kind: 'fold', label: 'Fold', amount: 0 }, CALL = { kind: 'call', label: 'Call 5', amount: 5 };
const RAISE = { kind: 'raise', label: 'Raise 15', amount: 15 };
const bet = (amount, pct = 50) => ({ kind: 'bet', label: `Bet ${amount} (${pct}%)`, amount });
const act = index => ({ type: 'action', index });

/** What the server says winning the pot is worth to each player (from level 99, where that is not the pot). */
let worth = null;
function decision(board, street, player, actions, freqs, pot = 10) {
  const dead = board.map(cardFromString);
  if (open !== SPOT) freqs = freqs.slice().reverse();   // the other solve plays it the other way round
  const hands = f => HELD.filter(h => !h.some(c => dead.includes(c))).map(([c1, c2]) => ({ c1, c2, combo: '', reach: 1, valid: 1, weight: 1, ev: 1, eq: 0.5, strategy: f }));
  return { node_type: 'action', street, board, player, actions, pot, ...(worth ? { worth } : {}), put: [pot / 2, pot / 2], players: [0, 1].map(p => ({ hands: hands(p === player ? freqs : null) })), history: [] };
}
/** Ways to the river: after bet, call the BB bets nine times in ten; after check, bet, call once in ten. */
const RIVER = { '1,1': 0.9, '0,1,1': 0.1 };
function node(path) {
  const at = path.findIndex(s => s.type === 'card');
  if (at < 0 && path.length === 1 && path[0].index === 1) return decision(FLOP, 0, 1, [FOLD, CALL], [0.5, 0.5], 15);
  if (at < 0 && path.length < 2) return decision(FLOP, 0, path.length, [CHECK, bet(5)], [0.7, 0.3]);
  if (at < 0) {
    const pot = path[0].index ? 20 : 10;
    const step = player => ({ kind: 'action', player, street: 0, pot: 10, actions: [CHECK, bet(5)], chosen: path[player].index });
    return { node_type: 'chance', street: 1, board: FLOP, pot, available_cards: TURN, history: [step(0), step(1)], players: [{ hands: [] }, { hands: [] }] };
  }
  const pot = path[0].index ? 20 : 10, board = [...FLOP, path[at].card], rest = path.slice(at + 1), river = rest.findIndex(s => s.type === 'card');
  const line = (river < 0 ? rest : rest.slice(0, river)).map(s => s.index).join(',');
  if (river >= 0) return decision([...board, rest[river].card], 2, 0, [CHECK, bet(10)], [1 - RIVER[line], RIVER[line]], 20);
  if (line === '') return decision(board, 1, 0, [CHECK, bet(5)], [0.5, 0.5], pot);
  if (line === '0') return decision(board, 1, 1, [CHECK, bet(5)], [0.5, 0.5], pot);
  if (line === '1' && raises) return decision(board, 1, 1, [FOLD, CALL, RAISE], [0.5, 0.4, 0.1], pot + 5);
  return decision(board, 1, line === '1' ? 1 : 0, [FOLD, CALL], [0.5, 0.5], pot + 5);
}

const library = new Map(), whys = [], dealt = [], asked = [];
/** A hand of Practice from the solve that is open: the user is second to act, after a check. */
const deal = () => ({
  solve: open.board, hero: 1, cards: open === SPOT ? ['QsQc', 'AhJh'] : ['8s8c', 'KcTc'], board: open.board.match(/../g), stack: open.effective_stack, start: open.starting_pot,
  history: [{ kind: 'action', street: 0, player: 0, chosen: 0, actions: [CHECK, bet(5)] }],
  decision: { street: 0, board: open.board.match(/../g), pot: open.starting_pot, path: [act(0)], actions: [CHECK, bet(5)], freqs: [0.5, 0.5], mine: [1, 0], held: 1, evs: [3, 2], eq: 0.5, ends: [true, false], folds: [null, 0.3] },
});
/** The game open in the Preflop Lab, and a decision of Practice in it. */
let game = null, level = 40;
const table = (positions, stack) => ({ positions, stack, posts: positions.map(p => ({ SB: 0.5, BB: 1 })[p] || 0), ante: 0 });
const first = seat => ({
  seat, cards: 'AhKh', config: game, history: [],
  decision: { street: 'pre', pos: game.positions[seat], pot: 1.5, path: [], actions: [{ kind: 'fold', label: 'Fold', to: 0 }, { kind: 'raise', label: 'Raise 2.5', to: 2.5 }], freqs: [0.5, 0.5], mine: [0, 1], held: 1, evs: [0, 1] },
});
const routes = {
  '/api/preflop/status': () => game && { state: 'done' },
  '/api/preflop/session': () => game && { config: game, iteration: 300, seats: [] },
  '/api/practice/preflop': b => first(b.seat),
  '/api/version': () => ({ version: '1', server_level: level }),
  '/api/status': () => ({ state: 'done', iteration: 300, exploit_pct: 0.3, tree: {}, spot_request: open }),
  '/api/locks/list': () => ({ locks: [], profile: [0, 0] }),
  '/api/locks/history': () => ({ undo: [], redo: [] }),
  '/api/node': async b => { ask?.(b.path); await wait(slow); return node(b.path); },
  '/api/why': async b => {
    await wait(30);
    const v = node(b.path), gain = v.player === 0 ? 1 : 9;   // tells whose decision it was asked for
    whys.push(b.path.map(s => s.card || s.index).join(' '));
    return { base: 0, target: b.target, aside: false, groups: [], hands: v.players[v.player].hands.map(h => ({ c1: h.c1, c2: h.c2, reach: 1, freq: 0.5, gain, parts: [gain, 0, 0, 0] })), parts: ['a', 'b', 'c', 'd'] };
  },
  '/api/reports/run': b => { library.set(b.name, { name: b.name, spot: b.spot, flops: [{ board: b.spot.board, points: [{ size: 50, ev: [1, 1], bet_freq: 0.5 }], verdict: { best: 50 } }] }); return { ok: true }; },
  '/api/reports/status': () => ({ running: false }),
  '/api/reports/get': b => library.get(b.name),
  '/api/hands': () => ({ sessions: [] }),
  '/api/practice': () => ({ rounds: [] }),
  '/api/practice/deal': async b => {
    if (b.round) return flops.deal(b);
    await wait(slow); dealt.push(open.board); return deal(); },
  '/api/practice/act': async b => { await wait(slow); return b.solve === open.board || flops.at === b.solve ? { history: [], end: { kind: 'blind' } } : null; },
  '/api/practice/why': b => { asked.push(b.chosen); return {}; },
};
/** Rounds with a new flop every hand: `next` is what the server has for the next hand. */
const flops = {
  rounds: [], ended: [], next: [], at: '',
  async deal({ round }) {
    if (round !== this.rounds.length || this.ended.includes(round)) return { status: 410, error: 'gone' };
    const { flop, ...more } = this.next.shift() || { flop: this.at };
    if (flop) this.at = flop;
    return flop ? { ...deal(), solve: flop, ...more, decision: { ...deal().decision, board: flop.match(/../g) } } : more;
  },
};
Object.assign(routes, {
  '/api/practice/lines': () => game && { config: game, publication: { session_id: 'a', revision: 1, published_iteration: 300 }, lines: [{ path: [0, 1, 0, 1], share: 0.1, seats: [3, 1], steps: [{ seat: 0, kind: 'fold' }, { seat: 1, kind: 'raise', to: 2.5 }, { seat: 2, kind: 'fold' }, { seat: 3, kind: 'call', to: 2.5 }] }] },
  '/api/preflop/export': b => ({ path: b.path, range_oop: 'AA', range_ip: 'KK', pot_bb: 5.5, eff_stack_bb: 97.5, rake_pct: 5, rake_cap: 2, publication: { published_iteration: 300, revision: 1, session_id: flops.game || 'a' } }),
  '/api/practice/flops': b => { flops.asked = b.spot; flops.rounds.push(b.spot); return { round: flops.rounds.length }; },
  '/api/practice/flops/end': b => { flops.ended.push(b.round); return { ok: true }; },
});
globalThis.fetch = async (url, opt = {}) => {
  const got = await routes[String(url).split('?')[0]]?.(opt.body ? JSON.parse(opt.body) : {});
  if (got?.status === 410) return reply(410, got);
  return got ? reply(200, got) : reply(400, { error: 'none' });
};

const { initStreetReports } = await import('../web/js/street_report_view.js');
/** A turn report of the flop that went `line`, on a page of its own. */
async function report(line = [0, 0]) {
  const el = new El('div'), sent = [], said = [];
  document.body.append(el);
  const view = initStreetReports(el, { toast: t => said.push(t), onChange() {}, openInBrowse: path => sent.push(path), openReport() {}, refreshReports() {} });
  await view.build({ path: line.map(act) });
  await until('the report is there', () => el.querySelector('#sr-tabs'));
  return {
    el, sent, said, view,
    tab: async k => { await el.querySelector(`#sr-tabs [data-k="${k}"]`).click(); await wait(30); },
    /** The buttons of the line above the report: the decision it is at. */
    here: () => el.querySelectorAll('.hist-seg.current button.hist-chip'),
    back: async () => { await el.querySelectorAll('.hist-seg').at(-2).querySelector('button.hist-chip').click(); await wait(60); },
    river: () => words(el.querySelector('.sr-path')).replace(/^.*RIVER/, 'RIVER'),
  };
}

// The report remembers what the current pot is worth, even if a different
// solve is opened while reading it. Where the EVs are not chips EQR needs the
// server to say what winning is worth, on both the chart and table.
for (const [pay, label, says] of [
  [{ icm: { payouts: [1, 0] } }, 'EQR'],
  [{ icm: { payouts: [50, 50] } }, 'ICM EV'],
  [{ icm: { payouts: [50, 50] } }, 'EQR', [20, 16]],
  [{ side_gains: [[3, -3], [-3, 3]] }, 'Side game EV'],
  [{ side_gains: [[3, -3], [-3, 3]] }, 'EQR', [20, 16]],
  [{ seven_deuce: { gain: 15, pay: 5 } }, 'Side game EV'],
]) {
  worth = says;
  open = { ...SPOT, ...pay };
  const page = await report();
  open = SPOT;
  for (const tab of ['chart', 'table']) {
    await page.tab(tab);
    const body = words(page.el.querySelector('#sr-body'));
    assert.ok(body.includes(label), `${tab} has ${label}: ${body}`);
    const control = tab === 'chart' ? '#sr-show [data-k="eqr"]' : 'th[data-sort="eqr0"]';
    assert.equal(!!page.el.querySelector(control), label === 'EQR', body);
    if (tab === 'table' && label !== 'EQR') assert.match(body, /EQR is unavailable/);
    if (tab === 'table' && says) {
      // EV, equity and EQR of each player: of 20 for the one and 16 for the other
      const nums = page.el.querySelector('.sr-table tr[data-card]').querySelectorAll('td').map(words).slice(-6);
      for (const p of [0, 1]) assert.equal(nums[3 * p + 2], `${(100 * nums[3 * p] / (says[p] * parseFloat(nums[3 * p + 1]) / 100)).toFixed(0)}%`, `${nums}`);
    }
  }
  worth = null;
  page.view.close();
}

// ----- the date over a report is the one the library has for it beside it, not one in the language of the browser -----
{
  const page = await report(), kept = () => page.view.list().find(m => m.name === page.view.name);
  await until('the report is in the library', kept);
  const context = words(page.el.querySelector('.sr-context'));
  assert.ok(context.endsWith(`read from the solve open in Browse, ${reportTimestamp(kept().created / 1000)}`), context);
  assert.match(context, / \d\d [A-Z][a-z]{2} \d{4}, \d\d:\d\d$/, 'day, month, year and a clock of 24 hours');
  page.view.close();
}

// ----- another spot is opened while a report is read: nothing of that one is in it -----
{
  /** The other spot opens as soon as the page asks for a line that `wanted` picks. */
  const otherAt = async (wanted, press, ended) => {
    ask = path => { if (wanted(path.map(s => s.card || s.index).join(' '))) { open = ELSE; ask = null; } };
    await press();
    await until('that has ended', ended);
    assert.equal(ask, null);
    open = SPOT;
  };
  const GONE = /that solve has changed or is no longer open/;
  // the cards
  const el = new El('div');
  document.body.append(el);
  const view = initStreetReports(el, { toast() {}, onChange() {}, openInBrowse() {}, openReport() {}, refreshReports() {} });
  await otherAt(at => at === '0 0 5d', () => view.build({ path: [0, 0].map(act) }), () => el.querySelector('.sr-error'));
  assert.match(words(el), GONE);
  assert.ok(!el.querySelector('#sr-tabs'), 'no cards of the other solve are shown');
  assert.equal(await view.open(view.list()[0]?.name), false, 'and none are kept');
  // the flop, for the paths
  const r = await report(), flop = () => words(r.el.querySelector('.sr-pcol') || new El('i'));
  await otherAt(at => at === '', () => r.tab('paths'), () => r.el.querySelector('#sr-error-top'));
  assert.match(words(r.el), GONE);
  await r.tab('paths');
  await until('the flop is read again', flop);
  assert.match(flop(), /Check 70%/);
  // the rivers
  let rivers = 0;
  const press = () => r.el.querySelector('#sr-rivers').click();
  await otherAt(at => at.split(' ').length > 5 && ++rivers === 10, press, () => r.el.querySelector('#sr-error-here'));
  assert.match(words(r.el), GONE);
  await press();
  await until('the rivers are read', () => !r.el.querySelector('#sr-rivers') && !r.el.querySelector('#sr-busy-here'));
  assert.deepEqual([...new Set(r.river().match(/again \d+%/g))], ['again 90%'], 'no rivers of the other solve are mixed in');
  const follow = r.el.querySelector('#sr-follow');
  follow.value = 'all';
  await follow.fire('change');
  assert.match(words(r.el.querySelector('#sr-body')), /keeps betting with the whole range, street by street/, 'Every hand stays picked');
  // why hands bet, card by card
  await r.tab('grids');
  whys.length = 0;
  await otherAt(at => at === '0 0 5d', () => r.el.querySelector('#sr-mode [data-k="why"]').click(), () => r.el.querySelector('.sr-error'));
  await r.tab('grids');
  await until('the rest is worked out', () => whys.length === 3);
  assert.deepEqual(whys, ['0 0 Ks', '0 0 5d', '0 0 5d'], 'what the other solve answered is asked again');
  await wait(60);
}

// ----- back to a decision while the next one's cards are read: "Reading the turn cards…" goes with it -----
{
  const r = await report();
  await r.here()[0].click(); await wait(60);
  const first = what => r.el.querySelectorAll('.hist-seg').at(-2).querySelectorAll('.hist-chip').find(c => what.test(words(c)));
  const busy = () => { const e = r.el.querySelector('#sr-busy'); return e.classList.contains('hidden') ? '' : words(e); };
  let read = 0;
  slow = 60; ask = () => { read += 1; };
  first(/Bet/).click();
  await until('its cards are asked for', () => read === 2);
  await first(/Check/).click();
  await wait(400);
  slow = 0; ask = null;
  assert.equal(busy(), '');
}

const at = path => path.map(s => s.card || s.index).join(' ');
/** Clicks on "Check", the other player's decision, as soon as `r` asks for a line that `wanted` picks. */
const checkAt = (r, wanted) => { ask = path => { if (wanted(at(path))) { ask = null; r.here()[0].click(); } }; };

// ----- READ THE RIVERS, and on to another decision while it reads: it stops there, and reads the rest later -----
{
  const r = await report(), press = () => r.el.querySelector('#sr-rivers').click(), again = () => [...new Set(r.river().match(/again \d+%/g))];
  await r.tab('paths');
  await r.here()[0].click(); await wait(60);   // all there is to read of the other decision is read before
  await r.back();
  let rivers = 0, late = 0;
  slow = 2;
  checkAt(r, line => line.split(' ').length > 5 && ++rivers === 10);
  press();
  await until('the user has gone on', () => rivers === 10);
  ask = () => { late += 1; };
  await wait(100);
  ask = null; slow = 0;
  assert.equal(late, 0, 'no river is asked for any more');
  assert.equal(words(r.el.querySelector('#sr-busy')), '', 'and the page does not say that it reads');
  await r.back();
  assert.deepEqual(again(), [], 'no rivers of the other decision under this one');
  await press();
  await until('the rivers are read', () => !r.el.querySelector('#sr-rivers') && !r.el.querySelector('#sr-busy-here'));
  assert.deepEqual(again(), ['again 90%']);
}

// ----- why hands bet, and on to another decision while it is worked out -----
{
  const r = await report();
  await r.tab('grids');
  whys.length = 0;
  checkAt(r, line => line === '0 0 Ks');
  r.el.querySelector('#sr-mode [data-k="why"]').click();
  await until('the other decision is worked out', () => whys.filter(x => x === '0 0 5d 0').length);
  await wait(100);
  await r.back();
  await until('the first one is worked out to its end', () => whys.includes('0 0 5d'));
  assert.deepEqual(whys.slice().sort(), ['0 0 5d', '0 0 5d 0', '0 0 Ks', '0 0 Ks 0'], 'each card of each decision once, and none in place of another');
}

// ----- a card of a report is opened in Browse only while its own spot is open -----
{
  const r = await report(), press = async what => { await r.el.querySelector(what).click(); await wait(20); };
  await r.tab('chart');
  await press('.sr-col');
  assert.deepEqual(r.sent.map(at), ['0 0 Ks']);
  open = ELSE;
  await press('.sr-col');
  await r.tab('table');
  await press('tr[data-card="5d"]');
  assert.equal(r.sent.length, 1, 'the line of this report means nothing in the other spot');
  assert.match(r.said.join(), /Another spot is open/);
  open = { ...SPOT, positions: ['SB', 'CO'] };
  await press('tr[data-card="5d"]');
  assert.deepEqual(r.sent.map(at), ['0 0 Ks', '0 0 5d'], 'other names for the seats are the same spot');
  open = SPOT;
}

// ----- the table, sorted by an action the next decision does not have -----
{
  raises = true;
  const r = await report();
  const table = () => r.el.querySelectorAll('.sr-table tr[data-card]').length;
  await r.here()[1].click(); await wait(60);   // "Bet 5": fold, call or raise
  await r.tab('table');
  await r.el.querySelector('th[data-sort="a2"]').click(); await wait(20);
  assert.equal(table(), 2);
  await r.back();
  await r.tab('table');
  assert.equal(table(), 2, 'every card is still in it');
  assert.match(words(r.el.querySelector('th.on')), /CARD/);
  raises = false;
}

// ----- a report that is left while it is still being read is not in the list: it could not be opened -----
{
  const r = await report();
  await until('the first one is kept', () => r.view.list().length);
  r.view.close();
  ask = path => { if (at(path) === '1 1 5d') { ask = null; r.view.close(); } };
  await r.view.build({ path: [1, 1].map(act) });
  assert.equal(ask, null);
  await wait(400);
  assert.ok(r.view.list().length);
  for (const { name } of r.view.list()) assert.ok(await r.view.open(name), `${name} opens from the list`);
}

// ----- the best size on one card, after two ways to play the flop: a report each, and the same spot again replaces its own -----
{
  for (const line of [[0, 0], [1, 1], [0, 0]]) {
    const r = await report(line);
    await r.tab('sizes');
    r.el.querySelector('#sr-sizes').value = '33 e';
    await r.el.querySelector('#sr-sweep').click();
    assert.match(r.said.splice(0).join(), /^“e” is not a percentage/);
    r.el.querySelector('#sr-sizes').value = '33 75';
    await r.el.querySelector('#sr-sweep').click();
    await until('the sizes are solved', () => r.el.querySelector('#sr-sweep-open'));
  }
  assert.deepEqual([...library].map(([name, x]) => [name, x.spot.starting_pot]), [['Best size 7h2c2dKs BB, pot 10', 10], ['Best size 7h2c2dKs BB, pot 20', 20]]);
}

// ----- three players: a number per seat, who has folded, and who calls the bet on the way to the river -----
{
  const { setSpotPlayers } = await import('../web/js/api.js');
  const THREE = { board: '7h2c2d', starting_pot: 9, stacks: [95, 95, 95], ranges: ['AA', 'KK', 'QQ'], seats: ['BB', 'CO', 'BTN'] };
  let spot = THREE, lock = null, full = [];
  /** On each street all check, or one bets 5 and the others fold or call. BB bets the river nine times in ten after a call by BTN alone. */
  const table = (path, light) => {
    const live = [true, true, true], put = [3, 3, 3], board = [...FLOP], history = [], fold = [];
    let street = 0, owed = false, who = 0, left = 3;
    const count = () => live.filter(Boolean).length, pot = () => put.reduce((a, b) => a + b), menu = () => (owed ? [FOLD, CALL] : [CHECK, bet(5)]);
    for (const s of path) {
      if (s.type === 'card') { board.push(s.card); [street, owed, who, left] = [street + 1, false, live.indexOf(true), count()]; history.push({ kind: 'card', card: s.card, street, pot: pot() }); continue; }
      const { kind } = menu()[s.index];
      history.push({ kind: 'action', player: who, street, pot: pot(), actions: menu(), chosen: s.index });
      if (kind === 'fold') { live[who] = false; fold.push(who); }
      if (kind === 'call' || kind === 'bet') put[who] += 5;
      if (kind === 'bet') { owed = true; left = count(); }
      left -= 1;
      do who = (who + 1) % 3; while (!live[who]);
    }
    if (!light) full.push(at(path));
    const often = street === 2 && fold.join() === '1' ? 0.9 : 0.4, dead = board.map(cardFromString), over = left === 0;
    const hands = p => HELD.filter(h => !h.some(c => dead.includes(c))).map(([c1, c2]) => ({ c1, c2, combo: '', reach: 1, valid: 1, weight: 1,
      ev: light || !live[p] ? null : p + 1, eq: light || !live[p] ? null : 0.5, strategy: !over && p === who ? [1 - often, often] : null }));
    return { node_type: over ? 'chance' : 'action', street: over ? street + 1 : street, board, pot: pot(), put, live, player: over ? null : who, actions: over ? [] : menu(),
      next: over ? [] : menu().map(a => (a.kind !== 'bet' && left === 1 ? 'chance' : 'action')), available_cards: over ? TURN : null, players: [0, 1, 2].map(p => ({ hands: hands(p) })), history };
  };
  Object.assign(routes, {
    '/api/mw/status': () => ({ state: 'done', iteration: 300, exploit_pct: 0.3, tree: {}, spot_request: spot }),
    '/api/mw/node': b => table(b.path, b.strategy_only),
    '/api/mw/locks/list': () => ({ locks: lock ? [lock] : [], profile: [0, 0] }),
    '/api/mw/locks/history': () => ({ undo: [], redo: [] }),
  });
  setSpotPlayers(3);

  const rows = r => r.el.querySelectorAll('.sr-table tr[data-card]').map(tr => tr.querySelectorAll('td').slice(5).map(words));
  const r = await report([0, 1, 0, 1]);   // CO bets the flop, BTN folds, BB calls
  assert.match(words(r.el), /BB · CO · BTN · pot 9/);
  await r.tab('table');
  assert.deepEqual(rows(r)[0], ['1.00', '50%', '11%', '2.00', '50%', '21%', 'folded'], 'EV, equity and EQR of a pot of 19');
  spot = { ...THREE, icm: { payouts: [50, 30, 20] } };
  const prizes = await report([0, 1, 0, 1]);
  await prizes.tab('table');
  assert.deepEqual(rows(prizes)[0], ['1.00', '50%', '2.00', '50%', 'folded']);
  assert.match(words(prizes.el), /ICM EV.*EQR is unavailable/);
  spot = THREE;

  // all check the flop: the way to a river has to say who calls
  const all = await report([0, 0, 0]);
  await all.tab('paths');
  assert.deepEqual(all.el.querySelectorAll('#sr-fway option').map(words), ['CO calls, BTN folds', 'CO folds, BTN calls', 'CO and BTN call']);
  full = [];
  const menu = all.el.querySelector('#sr-fway');
  assert.match(menu.dataset.tip, /^Who of the others calls the bet/);
  menu.value = '2';
  await menu.fire('change');
  await all.el.querySelector('#sr-rivers').click();
  await until('the rivers are read', () => !all.el.querySelector('#sr-rivers') && !all.el.querySelector('#sr-busy-here'));
  assert.deepEqual([...new Set(all.river().match(/again \d+%/g))], ['again 90%']);
  assert.deepEqual(full, [], 'no EV is asked for where none is shown');
  await all.tab('sizes');
  assert.match(words(all.el), /Trying sizes that are not in the solve/);
  assert.equal(all.el.querySelector('#sr-sweep'), null);

  // the seats' names are labels; locked play is a report of its own, and says so
  const again = async () => { await all.view.build({ path: [0, 0, 0].map(act) }); await wait(400); return all.view.list().map(m => m.positions.join(' ')); };
  assert.deepEqual(await again(), ['BB CO BTN']);
  spot = { ...THREE, seats: ['SB', 'BB', 'BTN'] };
  assert.deepEqual(await again(), ['SB BB BTN'], 'other names replace the report');
  lock = { path: [act(0)], line: ['Check'], player: 1, label: 'x', actions: ['Check', 'Bet 5'], freqs: [0.25, 0.75] };
  assert.deepEqual(await again(), ['SB BB BTN', 'SB BB BTN'], 'a lock does not');
  assert.match(all.el.querySelectorAll('[data-tip]').map(e => e.dataset.tip).join(), /You locked play in this solve: BB after Check \(Check 25%, Bet 5 75%\)/);
  setSpotPlayers(2);
}

// ----- Practice, at the first hand of a round from the open solve -----
const { initPractice } = await import('../web/js/practice.js');
async function round(pick) {
  const el = new El('div'), said = [], shown = [];
  document.body.append(el);
  const app = initPractice({ el, toast: t => said.push(t), openInMyHands() {}, openLine: path => shown.push(at(path)), openFlop: (solve, spot) => shown.push(`${solve} ${spot.board}`), sizes: () => ({ oop: [], ip: [] }), goTab() {} });
  const button = what => el.querySelector(`[data-p="${what}"]`);
  const r = {
    el, said, shown, app, button, says: () => words(el),
    press: async what => { await button(what).click(); await wait(20); },
    /** Answers CHECK, or BET, which is the mistake here. */
    answer: async word => { await el.querySelectorAll('[data-p="act"]').find(b => words(b).startsWith(word)).click(); },
  };
  dealt.length = asked.length = 0;
  await app.show();
  await until('the open solve is offered', () => button('deal'));
  if (pick) { await wait(20); await pick(r); }
  await r.press('deal');
  await until('a hand is dealt', () => button('act'));
  return r;
}

// ----- another spot is opened during a round: the round takes no hand of it -----
{
  const r = await round();
  assert.match(r.says(), /BTN vs BB/);
  await r.answer('CHECK');
  await until('the next hand is dealt ahead, from the same spot', () => dealt.length === 2);
  open = ELSE;
  await r.app.show();
  await r.press('go');
  await r.answer('CHECK');
  await until('the one after is asked for', () => dealt.length === 3);
  await r.press('go');
  assert.match(r.says(), /BTN vs BB.*Another spot was opened since this round began/);
  assert.ok(!r.button('act'), 'no hand of the other spot under the title of this one');
  await r.press('end');
  await r.press('more');   // DEAL MORE is more of the same round
  assert.match(r.says(), /BTN vs BB.*Another spot was opened/);
  await r.press('end');
  await until('the page for picking is back', () => r.button('deal'));
  await r.press('deal');
  assert.match(r.says(), /CO vs SB/);
  assert.ok(r.button('act'));
  open = SPOT;
}

// ----- another spot is opened while the picks are on screen: DEAL takes the one that is open now -----
{
  const r = await round(async x => {
    assert.match(x.says(), /The open spot, BTN vs BB/);
    open = ELSE;   // in another window, or on a phone
  });
  assert.match(r.says(), /^CO vs SB A♥ K♦ 5♠ You play CO · hand 1/);
  await r.answer('BET');
  await r.press('browse');
  assert.deepEqual([r.shown, r.said], [['0'], []], 'its hands are of the spot in its title');
  open = SPOT;
}

// ----- no spot is open any more, while a game in the Preflop Lab has lines: it does not turn into one of those -----
{
  game = table(['CO', 'BTN', 'SB', 'BB'], 100); level = 68;
  const status = routes['/api/status'];
  const el = new El('div'), said = [];
  document.body.append(el);
  const app = initPractice({ el, toast: t => said.push(t), openInMyHands() {}, openLine() {}, openFlop() {}, sizes: () => ({ oop: [], ip: [] }), goTab() {} });
  await app.show();
  await until('the open solve and the lines are offered', () => el.querySelector('[data-p="deal"]') && /BTN opens, BB calls/.test(words(el)));
  routes['/api/status'] = () => ({ state: 'idle' });
  await el.querySelector('[data-p="deal"]').click();
  await wait(30);
  assert.match(said.join(), /^No solve is open/);
  assert.equal(el.querySelector('[data-p="act"]'), null);
  assert.deepEqual(flops.rounds, []);
  routes['/api/status'] = status;
  game = null; level = 40;
}

// ----- the same with the game in the Preflop Lab, and a round of it takes no hand of another game -----
{
  const six = table(['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], 100), eight = table(['UTG', 'UTG1', 'LJ', 'HJ', 'CO', 'BTN', 'SB', 'BB'], 200);
  game = six;
  localStorage.setItem('gtopen-practice-form', JSON.stringify({ pseat: 'CO' }));
  const el = new El('div'), said = [];
  document.body.append(el);
  const app = initPractice({ el, toast: t => said.push(t), openInMyHands() {}, openLine() {}, goTab() {} });
  const press = async what => { await el.querySelector(`[data-p="${what}"]`).click(); await wait(30); };
  await app.show();
  await until('the game is offered', () => /6 seats, 100 bb/.test(words(el)));
  game = eight;
  await press('predeal');
  assert.match(words(el), /8 seats, 200 bb · you play CO/);
  assert.match(words(el), /YOUR MOVE A♥ K♥ CO/, 'the seat the hands are dealt to is the one in the title');
  game = six;
  await press('skip');
  assert.match(words(el), /8 seats, 200 bb.*Another game was opened in the Preflop Lab since this round began/);
  assert.equal(el.querySelector('[data-p="act"]'), null);
  game = eight;
  await press('go');   // (TRY AGAIN)
  assert.ok(el.querySelector('[data-p="act"]'), 'and goes on once its own is open again');
  assert.deepEqual(said, []);
  localStorage.removeItem('gtopen-practice-form');
  game = null;
}

// ----- it is being solved from another window: DEAL says so, and the picks come back by themselves once it has stopped -----
{
  const status = routes['/api/status'], view = new El('div'), el = new El('div'), said = [];
  view.className = 'view active';   // (a page that is not on screen asks nothing)
  view.append(el);
  document.body.append(view);
  const app = initPractice({ el, toast: t => said.push(t), openInMyHands() {}, openLine() {}, openFlop() {}, sizes: () => ({ oop: [], ip: [] }), goTab() {} });
  await app.show();
  await until('the open solve is offered', () => el.querySelector('[data-p="deal"]'));
  routes['/api/status'] = () => ({ ...status(), state: 'running' });
  await el.querySelector('[data-p="deal"]').click();
  await wait(30);
  assert.match(said.join(), /^This spot is being solved/);
  assert.equal(el.querySelector('[data-p="deal"]'), null);
  routes['/api/status'] = status;
  await until('DEAL is back', () => el.querySelector('[data-p="deal"]'));
  app.hide();
}

// ----- the round is ended while a hand is being dealt: the missed ones are dealt again at once -----
{
  const r = await round();
  await r.answer('BET');
  // (a press just as the hand ends only shows how it ended)
  await until('the next hand is on the table', async () => { await r.press('go'); return r.button('act'); });
  slow = 1e6;   // the one after that never comes
  await r.answer('CHECK');
  await r.press('go');
  assert.match(r.says(), /Dealing/);
  await r.press('end');
  await r.press('misses');
  assert.doesNotMatch(r.says(), /Dealing/);
  assert.ok(r.button('act'));
  slow = 0;
}

// ----- TRY IT AGAIN before the solve answers: the first answer counts, so its WHY is asked for too -----
{
  const r = await round();
  slow = 60;
  r.answer('BET');
  r.button('again').click();
  r.answer('CHECK');
  await until('both answers have their WHY', () => asked.length === 2);
  assert.deepEqual([...asked].sort(), [0, 1]);
  slow = 0;
}

// ----- SHOW IN BROWSE, only while the spot of the hand is open -----
{
  const r = await round();
  await r.answer('BET');
  await r.press('browse');
  assert.deepEqual(r.shown, ['0']);
  open = ELSE;
  await r.press('browse');
  assert.deepEqual(r.shown, ['0'], 'the line of this hand means nothing in the other spot');
  assert.match(r.said.join(), /another spot/);
  open = { ...SPOT, positions: ['SB', 'CO'] };
  await r.press('browse');
  assert.deepEqual(r.shown, ['0', '0'], 'other names for the seats are the same spot');
  open = SPOT;
}

// ----- a new flop for every hand of the open spot: waited for, played, and the same one again while the next is not ready -----
{
  const pickNew = async r => { await until('new flops are offered', () => /ALWAYS NEW/.test(r.says())); await r.el.querySelectorAll('[data-k="flop"]')[0].click(); };
  level = 68;
  flops.next = [{ wait: { board: 'QhTh6h', seconds: 1, left: 3 } }, { flop: 'QhTh6h' }, { flop: 'QhTh6h', next: { left: 130 } }, { flop: 'KsQd4d' }];
  const waiting = [];
  const r = await round(async x => { await pickNew(x); const look = setInterval(() => { if (/first flop/.test(x.says())) { waiting.push(x.says()); clearInterval(look); } }, 5); });
  assert.match(waiting[0], /BTN vs BB, new flops.*Solving the first flop Q♥ T♥ 6♥.*About 3 s left/);
  assert.match(r.says(), /A new flop every hand · you play BTN · hand 1/);
  assert.equal(flops.asked.board, '', 'the flop is the server’s to choose');
  const on = async word => { await r.answer(word); await until('it says how the hand ended', () => /NEXT HAND/.test(r.says())); await wait(320); await r.press('go'); await until('the next hand', () => r.button('act')); };
  await on('BET');
  assert.match(r.says(), /Same flop, the next one is ready in about 2 min · you play \w+ · hand 2/);
  await on('CHECK');
  assert.match(r.says(), /hand 3(?! · same)/);
  await r.answer('BET');
  await r.press('browse');
  assert.deepEqual(r.shown, ['KsQd4d KsQd4d']);

  // the server let go of the flops (nobody played for a while): the round goes on with a new one
  await wait(320);
  flops.ended.push(flops.rounds.length);
  flops.next = [{ flop: '9h8h2c' }];
  await r.press('go');
  await until('a hand on the new flop', () => r.button('act'));
  assert.equal(flops.rounds.length, 2);

  // the misses of a round that is over: graded by what was known, and nothing is asked of the server
  await r.press('end');
  assert.deepEqual(flops.ended, [1, 2], 'the server lets go of the flops');
  flops.at = '';
  asked.length = 0;
  await r.press('misses');
  await r.answer('BET');
  await until('it is graded', () => /NEXT HAND/.test(r.says()));
  await wait(60);
  assert.deepEqual([asked, /something|went wrong/i.test(r.says())], [[], false]);

  // END while the first flop is waited for: nothing goes on behind the page
  await r.press('end');
  await r.press('pick');
  await until('the picks are back', () => r.button('deal'));
  flops.next = Array(50).fill({ wait: { board: 'QhTh6h', seconds: 1 } });
  await r.press('deal');
  await until('it is waited for', () => /first flop/.test(r.says()));
  await r.press('end');
  const left = flops.next.length;
  await wait(900);
  assert.ok(flops.next.length >= left - 1);
  assert.equal(flops.ended.at(-1), flops.rounds.length);
}

// ----- a line of the Preflop Lab: the whole table, with the play before the flop -----
{
  game = table(['CO', 'BTN', 'SB', 'BB'], 100);
  flops.next = [{ flop: 'QhTh6h' }];
  const r = await round(async x => {
    await until('its lines are there', () => /BTN opens, BB calls/.test(x.says()));
    const select = x.el.querySelector('[data-k="line"]');
    select.value = 'BTN opens, BB calls';
    await select.fire('change');
    await wait(20);
    assert.match(x.says(), /a new one every hand/);
  });
  assert.deepEqual([flops.asked.starting_pot, flops.asked.positions], [5.5, ['BB', 'BTN']]);
  assert.match(r.says(), /BTN opens, BB calls.*A new flop every hand · you play BTN · hand 1/);
  assert.match(r.says(), /PREFLOP CO folds, you raise to 2\.5, SB folds, BB calls/);
  await r.press('end');
  await r.press('pick');
  // another game took its place since the lines were read: the path would be another line there
  await until('the picks are back', () => /BTN opens, BB calls/.test(r.says()));
  flops.game = 'b';
  const before = flops.rounds.length;
  await r.press('deal');
  assert.match(r.said.join(), /has changed/);
  assert.equal(flops.rounds.length, before);
  game = null; level = 40;
}

// ----- an open solve of three players: its own routes and its own board; a line of the Preflop Lab stays for two -----
{
  const { setSpotPlayers } = await import('../web/js/api.js');
  const THREE = { board: 'Ks9d4c7h2s', ranges: ['AA', 'QQ', 'JJ'], starting_pot: 30, stacks: [60, 60, 60], sizes: [], seats: ['SB', 'BB', 'BTN'] };
  const all = THREE.board.match(/../g), held = ['AsAc', 'QsQc', 'JhJd'];
  const step = player => ({ kind: 'action', street: 2, player, chosen: 0, actions: [CHECK, bet(15)] });
  const sent = [];
  Object.assign(routes, {
    '/api/mw/status': () => ({ state: 'done', iteration: 300, exploit_pct: 0.3, elapsed_secs: 1, tree: {}, spot_request: THREE }),
    // the SB has checked, the user is the BB
    '/api/mw/practice/deal': b => {
      sent.push(['deal', b]);
      return {
        solve: '3-a-1', hero: 1, cards: held, positions: THREE.seats, stacks: THREE.stacks, start: 30, path: [act(0)], history: [step(0)],
        decision: { street: 2, board: all, pot: 30, players: 3, path: [act(0)], actions: [CHECK, bet(15)], freqs: [0.5, 0.5], mine: [1, 0], held: 1, evs: [3, 2], unpriced: false, eq: 0.3, ends: [false, false], folds: [null, 0.2] },
      };
    },
    '/api/mw/practice/act': b => {
      sent.push(['act', b]);
      return { path: [act(0), act(0), act(0)], history: [step(0), step(1), step(2)], board: all, end: { kind: 'showdown', won: [30, 0, 0], ranks: ['Pair', 'Pair', 'Pair'] } };
    },
    '/api/mw/practice/why': b => {
      sent.push(['why', b]);
      const way = (often, ev) => ({ often, ev, base_ev: 3, gain: often * (ev - 3), raised: 0, ahead: 0, ties: 0, folds_better: 0, kinds: [] });
      return { why: null, whys: [{ base: 0, target: 1, groups: [{ folds: [0, 2], stays: [] }, { folds: [0], stays: [2] }], hands: [{ combo: 'QsQc', c1: 43, c2: 40, reach: 1, freq: 0, base_freq: 1, gain: -1, groups: [way(0.5, 15), way(0.5, -11)] }] }] };
    },
  });
  const deals = () => sent.filter(x => x[0] === 'deal').length;
  setSpotPlayers(3);

  // WHY after the answer is asked of the same solve, for the user's own cards: what SB and BTN do after a bet
  level = THREE_WHY_LEVEL;
  const w = await round();
  await w.answer('CHECK');
  await until('WHY came', () => /compared with your check/.test(w.says()));
  assert.deepEqual(sent.filter(x => x[0] === 'why'), [['why', { solve: '3-a-1', path: [act(0)], cards: 'QsQc', chosen: 0 }]]);
  assert.match(w.says(), /Bet 15 \(50%\) compared with your check .*Both fold 50%.*Heads-up with BTN 50%.*Checking is better\./);
  await until('its next hand is dealt ahead', () => deals() === 2);
  await w.press('end');
  sent.length = 0;

  level = 71;
  const r = await round(async x => {
    assert.match(x.says(), /The open spot, SB vs BB vs BTN/);
    assert.match(x.says(), /the solve plays the other two\. With three players every hand is on the board of the open solve\./);
    assert.doesNotMatch(x.says(), /ALWAYS NEW|EITHER/);
    assert.deepEqual(x.el.querySelectorAll('[data-k="seat3"]').map(words), ['SB', 'BB', 'BTN', 'ANY']);
    await x.el.querySelectorAll('[data-k="seat3"]')[1].click();
  });
  assert.deepEqual(sent, [['deal', { seat: 1, street: 2, close: false }]]);
  assert.match(r.says(), /SB vs BB vs BTN.*You play BB · hand 1.*SB checks\. Your move\./);
  await r.answer('CHECK');
  await until('it says how the hand ended', () => /NEXT HAND/.test(r.says()));
  assert.deepEqual(sent[1], ['act', { solve: '3-a-1', path: [act(0)], hero: 1, cards: held, chosen: 0 }]);
  assert.match(r.says(), /BTN checks\. SB wins 30 bb\. SB had A♠ A♣.*; BTN had J♥ J♦/);
  await until('the next hand is dealt ahead', () => deals() === 2);
  await wait(60);
  assert.deepEqual([asked, dealt, sent.filter(x => x[0] === 'why')], [[], [], []], 'an older program has no WHY with three players, and nothing is asked of a two-player solve');
  await r.press('browse');
  assert.deepEqual(r.shown, ['0']);

  // a spot of two players is opened: the round takes no hand of it, and asks its own kind of solve for none
  setSpotPlayers(2);
  await wait(320);
  await r.press('go');
  await r.answer('CHECK');
  await until('that hand ended too', () => /NEXT HAND/.test(r.says()));
  await wait(320);
  await r.press('go');
  assert.match(r.says(), /SB vs BB vs BTN.*Another spot was opened since this round began/);
  assert.deepEqual([deals(), dealt], [2, []]);
  await r.press('end');

  // a line of the Preflop Lab beside the solve of three: its flops are solved for two, and dealt by the routes for two
  setSpotPlayers(3);
  game = table(['CO', 'BTN', 'SB', 'BB'], 100);
  flops.game = null;
  flops.next = [{ flop: 'QhTh6h' }];
  await r.press('pick');
  await until('its lines are there', () => /BTN opens, BB calls/.test(r.says()));
  const select = r.el.querySelector('[data-k="line"]');
  select.value = 'BTN opens, BB calls';
  await select.fire('change');
  await wait(20);
  assert.match(r.says(), /a new one every hand/);
  assert.doesNotMatch(r.says(), /With three players/);
  assert.deepEqual(r.el.querySelectorAll('[data-k="seat"]').map(words), ['BTN', 'BB', 'EITHER']);
  const before = flops.rounds.length;
  await r.press('deal');
  await until('a hand of the line is dealt', () => r.button('act'));
  assert.deepEqual([deals(), flops.rounds.length - before], [2, 1]);
  assert.match(r.says(), /BTN opens, BB calls.*A new flop every hand/);

  // a server from before: the box says what the solve of three needs, and there is nothing to press
  game = null; level = 70;
  await r.press('end');   // (no hand was answered: the picks are back, and read again)
  await until('it says so', () => /The solve that is open has three players\. This needs the newer GTOpen program/.test(r.says()));
  assert.ok(!r.button('deal'));
  setSpotPlayers(2); level = 40;
}

assert.deepEqual(other, []);
console.log('page solves: ok');
process.exit(0);
