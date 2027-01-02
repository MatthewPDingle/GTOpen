#!/usr/bin/env node
// Uses GTOpen at random, to find what nobody thought of testing.
//
//   node tools/random_use.mjs api     calls of the server: spots, locks, solves, walks through trees, saves
//   node tools/random_use.mjs page    clicks, words and keys on the page, in Chrome
//
//   --seconds N     how long (120)
//   --seed N        which way it goes (1). The same number starts the same way, but a solve that takes longer
//                   or shorter than before can turn it another way
//   --tab NAME      page: comes back to this tab again and again (preflop, setup, browse, reports, hands, practice)
//   --server PATH   the server program. Without it: target/release/gto-server, which is built first when it is not there
//   --chrome PATH   Google Chrome, when it is not in the usual place
//
// It says what went wrong and the last things done before it, and ends with 1 if anything did. A refusal in words
// (a 400) is no fault: most of what it asks makes no sense. The server runs in a new folder with an empty saves/
// (own_app.mjs), so it touches nobody's solves, and shares nothing.
import { parseArgs } from 'node:util';
import { ask, errors, page, send, site, sleep, startChrome, startServer, until } from './own_app.mjs';

const { values: options, positionals: [what = ''] } = parseArgs({
  options: {
    seconds: { type: 'string', default: '120' }, seed: { type: 'string', default: '1' }, tab: { type: 'string' },
    server: { type: 'string' }, chrome: { type: 'string' },
  },
  allowPositionals: true,
});

// ------------------------------------------------------------------ the dice

let dice = Math.imul(+options.seed, 2654435761) >>> 0;
/** A number from 0 up to 1: the same ones for the same seed. */
function rnd() {
  dice = (dice + 0x6D2B79F5) >>> 0;
  let t = Math.imul(dice ^ (dice >>> 15), dice | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
}
const int = n => Math.floor(rnd() * n);
const pick = list => list[int(list.length)];
const chance = p => rnd() < p;
const times = (n, make) => Array.from({ length: n }, (_, i) => make(i));
/** One of `[what, how often]`. */
function draw(list) {
  let left = rnd() * list.reduce((sum, [, weight]) => sum + weight, 0);
  return (list.find(([, weight]) => (left -= weight) < 0) ?? list[0])[0];
}

// ----------------------------------------------------------- what went wrong

const last = []; // the last things done
const told = new Set();
let steps = 0, faults = 0;
function did(text) {
  last.push(text.slice(0, 400));
  if (last.length > 12) last.shift();
}
/** Counts it, and says it the first time with what was done before. */
function wrong(text, kind = text.replace(/\d+/g, 'N').slice(0, 90)) {
  faults++;
  if (told.has(kind)) return;
  told.add(kind);
  console.log(`\nWRONG (step ${steps}): ${text}\n   ${last.join('\n   ')}`);
}

// ------------------------------------------------------ calls of the server

async function call(path, body, { method, quiet } = {}) {
  if (!quiet) did(`${path} ${body ? JSON.stringify(body) : ''}`);
  let timer;
  const patience = new Promise(done => { timer = setTimeout(done, 120000); });
  const answer = await Promise.race([ask(path, body, method), patience]).catch(e => ({ status: 0, text: e.message }));
  clearTimeout(timer);
  if (!answer) wrong(`${path} has no answer after two minutes`);
  const { status, text } = answer ?? { status: 0, text: '' };
  if (!quiet) did(`   ${status} ${text.slice(0, 160).replaceAll('\n', ' ')}`);
  if (answer && (!status || status >= 500)) wrong(`${path} answers ${status} ${text.slice(0, 200)}`);
  let json = null;
  try { json = JSON.parse(text); } catch { /* words */ }
  return { ok: status === 200, status, text, json };
}
const post = (path, body = {}) => call(path, body);
const get = path => call(path);

const HANDS = ['QQ+,AKs,AKo', 'TT-77,AQs-ATs,KQs', 'JTs,T9s,98s,87s,76s', 'A5s-A2s,KTs+', '66-22,AJs', 'AA,72o', 'QQ-99:0.5,AJs+,KQs:0.25',
  '55+,A9s+,KTs+,QTs+,JTs,AJo+,KQo', 'KK', '22+,A2s+,K9s+,Q9s+,J9s+,T8s+,ATo+,KJo+', 'AhAd,KsKd,7c2d'];
const BETS = ['33', '75', '50', '33 75', '150', 'a', '20 60 120', '', 'a300', '25', '100 a'];
const RAISES = ['60', '3x', 'a', '', '50 100', '2.5x'];
const menus = donk => times(3, () => ({ bet: pick(BETS), raise: pick(RAISES), ...donk && { donk: chance(0.2) ? pick(BETS) : '' } }));
function board(cards) {
  const deck = new Set();
  while (deck.size < cards) deck.add(pick([...'23456789TJQKA']) + pick([...'cdhs']));
  return [...deck].join('');
}
const prizes = players => ({
  payouts: pick([[50, 30, 20], [100], [60, 40]]), others: pick([[], [100], [35, 80, 120]]),
  ...chance(0.4) && { bounties: { seats: times(players, () => int(12) + 1), elsewhere: 10, paid: pick([0.5, 1]) } },
});
/** A side game as the Lab sends it with a flop: what each player gains when a given one wins the pot. */
const gains = players => times(players, winner => times(players, p => (p === winner ? pick([1, 6, 20]) : -pick([0, 0.5, 3]))));
/** The prize for 7-2 as the Lab sends it with a flop for two: what the winner gets, and what the other player pays of it. */
const prizeOf72 = () => ({ gain: pick([5, 25]), pay: pick([5, 1]), ...chance(0.4) && { suited: false } });
/** The rake, or the prizes, or a side game, or neither. */
function money(players) {
  if (chance(0.25)) return { rake_pct: 5, rake_cap: pick([0, 1, 3]) };
  const more = chance(0.2) ? { icm: prizes(players) } : players < 4 && chance(0.15) ? { side_gains: gains(players) } : players === 2 && chance(0.2) && { seven_deuce: prizeOf72() };
  return { rake_pct: 0, rake_cap: 0, ...more };
}
const cards = () => draw([[3, 1], [4, 5], [5, 6]]);
const twoPlayers = (n = cards()) => ({
  board: board(n), range_oop: pick(HANDS), range_ip: pick(HANDS), starting_pot: pick([10, 55.5, 6]), effective_stack: pick([5, 40, 97, 200, 13.5]),
  allin_threshold: pick([67, 85, 30]), add_allin: chance(0.2), max_raises: 1 + int(3), oop: menus(true), ip: menus(true), ...money(2),
});
const threePlayers = (n = cards()) => ({
  board: board(n), ranges: times(3, () => pick(HANDS)), starting_pot: pick([15, 30, 7.5]), stacks: [pick([5, 40, 97]), pick([20, 60, 200]), pick([10, 80])],
  allin_threshold: pick([67, 85]), add_allin: chance(0.1), max_raises: 1 + int(2),
  ...chance(0.3) ? { seat_sizes: times(3, () => menus(false)) } : { sizes: menus(false) }, ...money(3),
});
/** Four players are solved on the processor alone: few sizes, and little behind on a flop. */
const fourPlayers = (n = draw([[3, 1], [4, 4], [5, 8]])) => {
  const cards = board(n), behind = [[3, 6], [5, 20, 40], [5, 40, 97]][n - 3];
  const menu = () => times(3, () => ({ bet: pick(['33', '75', 'a', '', '50 a', 'a300']), raise: pick(['', '60', 'a', '3x']) }));
  const out = pick(['', '', '', '2c', '7d8d']).match(/../g)?.filter(card => !cards.includes(card)).join('') ?? '';
  return {
    board: cards, dead: out, ranges: times(4, () => pick(n === 5 ? HANDS : HANDS.slice(0, 6))), starting_pot: pick([20, 7.5, 60]), stacks: times(4, () => pick(behind)),
    allin_threshold: pick([67, 85]), max_raises: int(n === 5 ? 3 : 2), sizes: chance(0.3) ? times(4, menu) : menu(), ...money(4),
  };
};

let players = 0; // of the spot the server holds: 0 for none
let spot = null; // the request it was built from
let together = false; // several calls at once: each may change what the others look at
const BASE = { 2: '/api', 3: '/api/mw', 4: '/api/mw4' };
const SPOT = { 2: twoPlayers, 3: threePlayers, 4: fourPlayers };
const at = path => (BASE[players] ?? '/api') + path;
/** What the server holds now. */
async function whatIsOpen() {
  const open = [];
  for (const n of [2, 3, 4]) {
    const { json } = await get(`${BASE[n]}/status`);
    if (json?.tree) open.push([n, json.spot_request]);
  }
  if (open.length > 1) wrong('two spots are open at once');
  [players, spot] = open.at(-1) ?? [0, null];
}
async function build() {
  const n = draw([[2, 9], [3, 7], [4, 4]]), config = SPOT[n]();
  if (n === 4 && chance(0.3)) await post('/api/mw4/estimate', config);
  await post(`${BASE[n]}/spot`, config);
  await whatIsOpen();
}
/** Waits for the end of the solve at `path`, and stops it after `limit` ms. */
async function ended(path, limit) {
  for (const start = Date.now(); ;) {
    const status = (await call(`${path}/status`, undefined, { quiet: true })).json;
    if (status?.state !== 'running') {
      did(`   it ended: ${status?.state} after ${status?.iteration} rounds ${status?.gpu_note ?? ''}`);
      if (status?.state === 'error') wrong(`a solve ended with ${status.error}`);
      return status;
    }
    const time = Date.now() - start;
    if (time > limit + 60000) { wrong(`a solve goes on a minute after STOP`); return status; }
    if (time > limit) await call(`${path}/stop`, {}, { quiet: true });
    await sleep(40);
  }
}
async function solve() {
  if (!players) return build();
  await post(at('/solve'), { max_iterations: pick([1, 10, 30, 60, 120]), target_exploit_pct: pick([0.1, 0.5, 2, 0]) });
  if (chance(0.15)) return; // whatever comes next meets a solve
  if (chance(0.2)) { await sleep(int(300)); await post(at('/stop')); }
  await ended(at(''), 40000);
}

const near = (a, b, by) => Math.abs(a - b) <= by;
const sum = list => list.reduce((a, b) => a + b, 0);
/** What is true of every answer about a decision, a card to come or an end. */
function check(view, where) {
  if (!view?.players) return wrong(`${where}: no players in ${JSON.stringify(view).slice(0, 80)}`);
  for (const { hands } of view.players) {
    for (const { combo, reach, eq, strategy } of hands) {
      if (!(reach >= 0 && reach <= 1.0001)) return wrong(`${where}: ${combo} is there ${reach} of the time`);
      if (eq != null && !(eq >= -0.001 && eq <= 1.001)) return wrong(`${where}: ${combo} has equity ${eq}`);
      if (!strategy) continue;
      if (strategy.length !== view.actions.length) return wrong(`${where}: ${strategy.length} shares for ${view.actions.length} actions`);
      if (!near(sum(strategy), 1, 0.002) || strategy.some(f => !(f >= -1e-6))) return wrong(`${where}: ${combo} plays ${strategy}`);
    }
  }
  const deciding = view.players[view.player]?.hands;
  if (view.node_type === 'action' && deciding?.length && !deciding.some(h => h.strategy)) wrong(`${where}: nobody has a play at a decision`);
  // without rake, prizes and a side game the players share the whole pot
  if (together || !spot || spot.icm || spot.side_gains || spot.seven_deuce || spot.rake_pct > 0) return;
  const shares = view.players.map(({ hands }) => {
    const priced = hands.filter(h => h.ev != null && h.valid != null), weight = sum(priced.map(h => h.reach * h.valid));
    return weight > 1e-12 ? sum(priced.map(h => h.ev * h.reach * h.valid)) / weight : NaN;
  });
  if (Math.abs(sum(shares) - view.pot) > Math.max(0.02, view.pot * 0.004)) wrong(`${where}: EVs of ${shares.map(x => x.toFixed(3))} in a pot of ${view.pot}`);
}
/** Goes down a tree at random as far as `read` tells the way: `{ path, view }`, and what was refused. */
async function walk(read, most = 9) {
  const path = [];
  for (let view = null; ;) {
    const answer = await read([...path]);
    if (!answer.ok) return { path, view, refused: answer };
    view = answer.json.view ?? answer.json;
    const goOn = path.length < most && chance(0.85);
    if (goOn && view.node_type === 'action') path.push({ type: 'action', index: int(view.actions.length) });
    else if (goOn && view.node_type === 'chance' && view.available_cards?.length) path.push({ type: 'card', card: pick(view.available_cards) });
    else return { path, view };
  }
}
const node = path => post(at('/node'), { path });
/** A random place in the open spot. */
async function look() {
  if (!players) await build();
  if (!players) return {};
  const { path, view, refused } = await walk(node);
  if (refused && !together) wrong(`a way the server offers is refused: ${refused.text.slice(0, 160)}`);
  if (refused) return {};
  check(view, `${players} players at ${JSON.stringify(path)}`);
  return { path, view };
}

async function lock() {
  const { path, view } = await look();
  if (view?.node_type !== 'action') return;
  const freqs = () => view.actions.map(() => (chance(0.3) ? 0 : int(100)));
  const mode = pick([{ kind: 'freeze' }, { kind: 'range', freqs: freqs() }, { kind: 'fit', freqs: freqs() },
    { kind: 'hands', edits: times(1 + int(4), () => ({ combo: pick(view.players[view.player].hands)?.combo ?? 'AsAd', freqs: freqs() })) }]);
  await post(at('/lock'), { path, mode, label: pick(['', 'check 50%']), ...chance(0.2) && { lock_path: true } });
  if (chance(0.5)) await look();
}
const locks = () => pick([() => post(at('/locks/undo')), () => post(at('/locks/redo')), () => post(at('/locks/clear')), () => get(at('/locks/list')), () => get(at('/locks/history'))])();
/** What the views of Browse and Practice ask. */
async function read() {
  const { path, view } = await look();
  if (!view) return;
  const seat = int(players), deal = path.findIndex(step => step.type === 'card'), acts = view.node_type === 'action';
  await pick([
    async () => {
      const { ok, json } = await post(at('/exploit'), { path, exploiter: seat });
      if (ok && !together && json.hands.length !== view.players[seat].hands.length) wrong(`exploit: ${json.hands.length} hands for ${view.players[seat].hands.length}`);
    },
    () => deal > 0 && post(at('/runouts'), { path: path.slice(0, deal) }),
    () => {
      const kinds = hands => hands.map(() => int(4));
      const groups = players === 3 ? view.players.map(p => kinds(p.hands)) : kinds(view.players[1 - view.player]?.hands ?? []);
      return acts && post(at('/why'), { path, groups, ...chance(0.7) && { target: int(view.actions.length) } });
    },
    () => (players === 2 ? post('/api/trust', { trust: pick([1, 0.7, 0.3]) }) : get(pick(['/api/saves', '/api/mw/saves']))),
    () => post(at('/practice/deal'), { street: int(3), close: chance(0.3), ...chance(0.5) && { seat } }),
  ])();
}
/** Waits until work beside the open solve ends, and stops it after 40 seconds. */
async function atRest(path, stop, runs) {
  for (const start = Date.now(); ;) {
    const status = (await call(path, undefined, { quiet: true })).json;
    if (!runs(status)) return status;
    if (Date.now() - start > 40000) await call(stop, {}, { quiet: true });
    await sleep(50);
  }
}
/** "Other bet sizes" at a decision. */
async function otherSizes(path) {
  const { ok } = await post('/api/resize', { path, menus: times(1 + int(2), () => pick(BETS)) });
  if (!ok || chance(0.25)) return;
  const status = await atRest('/api/resize', '/api/resize/stop', s => s?.running);
  for (const row of status?.rows ?? []) if (sum(row.freqs ?? []) > 1.005 || !Number.isFinite(row.ev)) wrong(`a row of other sizes says ${JSON.stringify(row)}`);
  if (!status?.rows?.length) return;
  const row = int(status.rows.length);
  const inside = await walk(way => post('/api/resize/node', { id: status.id, row, path: [...path, ...way] }), 5);
  if (inside.view) check(inside.view, `other sizes at ${JSON.stringify(path)}, then ${JSON.stringify(inside.path)}`);
}
/** SOLVE in Browse, from a decision on, and its UNDO. */
async function solveOn(path, before) {
  const { ok } = await post('/api/subgame/solve', { path, max_iterations: pick([1, 20, 100]), target_exploit_pct: pick([0.05, 1]) });
  if (!ok || chance(0.25)) return;
  const status = await atRest('/api/subgame/status', '/api/subgame/stop', s => s?.state === 'running');
  did(`   it ended: ${status?.state} after ${status?.iteration} rounds ${status?.error ?? ''}`);
  const after = await node(path);
  if (after.ok) check(after.json, `solved on from ${JSON.stringify(path)}`);
  if (!status?.applied || chance(0.5)) return;
  if (!(await post('/api/subgame/undo')).ok || together) return;
  const again = await node(path), difference = again.ok ? other(before, again.json) : again.text.slice(0, 160);
  if (difference) wrong(`after UNDO of a solve from a decision on: ${difference}`, 'after UNDO');
}
async function solveFrom() {
  const { path, view } = await look();
  if (view?.node_type === 'action') await (players === 2 && chance(0.5) ? solveOn(path, view) : otherSizes(path));
}
/** The first hand that plays differently in two answers about the same decision. */
function other(a, b) {
  const [was, is] = [a, b].map(v => v.players[v.player]?.hands ?? []);
  const i = was.findIndex((h, i) => h.strategy && h.reach > 0.02 && h.strategy.some((f, k) => !near(f, is[i]?.strategy?.[k], 0.02)));
  return i < 0 ? null : `${was[i].combo} plays ${is[i]?.strategy} and not ${was[i].strategy}`;
}
async function saves() {
  const name = `at random ${int(3)}`;
  if (chance(0.45)) {
    await post(`${BASE[2 + int(3)]}/load`, { name });
    return whatIsOpen();
  }
  if (chance(0.25)) return deleteSave(name, 2 + int(3));
  const { path, view } = await look();
  if (!view || !(await post(at('/save'), { name })).ok || together) return;
  // a save gives back what was there
  const before = players;
  const { ok, text } = await post(at('/load'), { name });
  if (!ok) return wrong(`a save that was just written does not open: ${text.slice(0, 160)}`);
  await whatIsOpen();
  if (players !== before) return wrong(`a save of ${before} players opens with ${players}`);
  const again = await node(path);
  if (!again.ok) return wrong(`a decision is gone after LOAD: ${again.text.slice(0, 160)}`);
  const difference = other(view, again.json);
  if (difference) wrong(`after LOAD ${difference}`, 'after LOAD');
}
/** DELETE takes one save: the others stay, and so does the solve that is open. */
async function deleteSave(name, of) {
  const list = async () => ((await get('/api/saves')).json ?? []).map(save => `${save.name} for ${save.players}`);
  const before = await list(), open = players, one = `${name} for ${of}`;
  const { ok, text } = await post('/api/saves/delete', { name, players: of });
  if (together) return;
  if (ok !== before.includes(one)) wrong(`deleting "${one}" out of [${before}] answers ${text.slice(0, 160)}`, 'deleting');
  const after = await list(), left = before.filter(save => save !== one);
  if (`${after}` !== `${left}`) wrong(`"${one}" was deleted and the saves are [${after}], not [${left}]`, 'after DELETE');
  await whatIsOpen();
  if (players !== open) wrong(`deleting a save changes the open solve from ${open} players to ${players}`);
}
async function reports() {
  const small = chance(0.3) ? { three: { ...threePlayers(3), ranges: ['QQ+', 'AKs,JTs', 'TT-88'] } } : { spot: { ...twoPlayers(3), range_oop: 'QQ+,JTs', range_ip: 'TT-88,AQs' } };
  const request = { name: `at random ${int(3)}`, flops: 1, boards: [board(3)], max_iterations: 20, target: 3, ...small };
  await pick([() => post('/api/reports/run', request), () => post('/api/reports/queue', request), () => post('/api/reports/estimate', request),
    () => post('/api/reports/stop'), () => get('/api/reports'), () => get('/api/reports/status')])();
}

// ----- the Preflop Lab
const SEATS = { 2: ['SB', 'BB'], 3: ['BTN', 'SB', 'BB'], 4: ['CO', 'BTN', 'SB', 'BB'] };
let seats = 0; // of the game the Lab holds: 0 for none
/** A side game of the table. Some of them are over before they begin, and refused. */
const sideGame = (n, amount = pick([0.5, 3, 20])) => pick([
  { kind: 'stand_up', amount, standing: times(n, () => chance(0.7)) },
  { kind: 'squid', amount, held: times(n, () => pick([0, 0, 1, 3])), ...chance(0.3) && { pots_left: 1 + int(6) } },
  { kind: 'seat_prize', amount, seat: int(n) },
  { kind: 'seven_deuce', amount, suited: chance(0.5), everyone: chance(0.5) },
]);
async function game() {
  const n = pick([2, 2, 3, 3, 4]), payouts = chance(0.3), net = chance(0.7), blockers = chance(0.8);
  const config = {
    positions: SEATS[n], stack: pick([10, 25, 60, 100]), posts: [...Array(n - 2).fill(0), 0.5, 1], ante: chance(0.3) ? 0.125 : 0, limp: chance(0.5),
    open_raises: pick([[2.5], [2, 3], [], [2.2]]), raise_mults: [3], raise_mults_oop: [4], fourbet_mults: [2.3], fourbet_mults_oop: [2.7],
    limper_extra: 1, caller_extra: 1, max_raises: 1 + int(4), add_allin: chance(0.4), allin_threshold: 0.3,
    rake_pct: payouts ? 0 : pick([0, 5]), rake_cap: 3, realization: net ? 'leafnet' : 'balanced', ...net && { leaf_net: 'v4', leaf_net_3p: 'v1' },
    card_removal: blockers, folded_cards: blockers && n > 2 && chance(0.7),
    ...payouts ? { icm: { payouts: [50, 30, 20], field: pick([[], [40, 80]]) } } : chance(0.35) && { side_game: sideGame(n) },
  };
  if (chance(0.3)) await post('/api/preflop/estimate', config);
  if ((await post('/api/preflop/spot', config)).ok) seats = n;
}
async function solveGame() {
  if (!seats) return game();
  await post('/api/preflop/solve', { iterations: pick([5, 60, 150]), target_gap: pick([0.05, 0.001]) });
  if (chance(0.15)) return;
  if (chance(0.2)) { await sleep(int(300)); await post('/api/preflop/stop'); }
  const status = await ended('/api/preflop', 60000);
  if (status?.evs?.some(ev => !Number.isFinite(ev))) wrong(`the seats of a preflop game make ${status.evs}`);
}
async function lookInGame() {
  if (!seats) await game();
  const path = [];
  for (let view = null; seats;) {
    const { ok, json } = await post('/api/preflop/node', { path: [...path] });
    if (!ok) return { path, view };
    view = json;
    for (const row of view.strategy ?? []) if (row.length && !near(sum(row), 1, 0.003) && sum(row) !== 0) wrong(`a preflop hand plays ${row}`);
    if (!view.actions?.length || chance(0.2)) return { path, view };
    path.push(int(view.actions.length));
  }
  return {};
}
async function useGame() {
  const { path, view } = await lookInGame();
  if (!view) return;
  const freqs = () => (view.actions ?? []).map(() => int(100));
  const mode = chance(0.5) ? { kind: 'range', freqs: freqs() } : { kind: 'hands', edits: [{ combo: pick(['AKs', 'AA', '72o', 'T9s']), freqs: freqs() }] };
  const name = `at random ${int(2)}`;
  await pick([
    () => post('/api/preflop/export', { path }), () => post('/api/preflop/export3', { path }), () => post('/api/preflop/action-evs', { path }),
    () => post('/api/preflop/lock', { path, mode }), () => post('/api/preflop/unlock', { path }), () => post('/api/preflop/hero', { seat: chance(0.3) ? null : int(seats) }),
    () => post('/api/preflop/trust', { trust: pick([1, 0.6]) }), () => get('/api/preflop/session'), () => post('/api/preflop/save', { name }),
    () => post('/api/preflop/saves/delete', { name }),
    async () => { const { ok, json } = await post('/api/preflop/load', { name }); if (ok) seats = json.config.positions.length; },
  ])();
}

const CALLS = [[build, 7], [solve, 12], [look, 12], [lock, 7], [locks, 6], [read, 10], [solveFrom, 8], [saves, 7], [reports, 3],
  [game, 2], [solveGame, 4], [lookInGame, 3], [useGame, 6]];
async function useServer() {
  const next = draw(CALLS);
  if (!chance(0.12)) return next();
  did('at once:');
  together = true;
  await Promise.all([next(), look(), ...chance(0.5) ? [draw(CALLS)()] : []]);
  together = false;
  await whatIsOpen();
}

// ------------------------------------------------------------------ the page

const WORDS = ['', '0', '-5', '1e9', 'abc', '33 75', '2.5', '100', 'AKs', 'QQ+,AKs,T9s:0.5', 'AsKd2h', 'Ts7h2c4d', '   ', 'a', '3x', '99999', '0.5', '<b>x</b>', '2,3', '한글', "it's", '20', 'JJ-88'];
const KEYS = ['Escape', 'Enter', 'Tab', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', ' ', 'Backspace', ...'fcraFㄹ123+-'];
const TABS = ['preflop', 'setup', 'browse', 'reports', 'hands', 'practice'];
/** Before each look at the page: nothing may leave it, and nobody's clipboard is written to. */
const fence = () => page(() => {
  window.open = () => null;
  navigator.clipboard.writeText = async () => {};
  document.addEventListener('click', e => { if (e.target.closest?.('a[href]:not([href^="#"])')) e.preventDefault(); }, true);
});
/** In the page: does one thing somebody could do there, and says what. */
function anything(r, words) {
  const seen = e => e.offsetParent && e.getBoundingClientRect().width > 1 && getComputedStyle(e).visibility !== 'hidden';
  const no = e => e.disabled || e.closest('#share-item, #share-panel, .version, [type=file]');
  const windows = [...document.querySelectorAll('dialog[open], [role=dialog]')].filter(seen);
  const all = (selector, more = () => true) => [...(r[5] < 0.7 && windows.at(-1) || document).querySelectorAll(selector)].filter(e => seen(e) && !no(e) && more(e));
  const kinds = [['button, [role=button], summary, .cell, td, th, li, [tabindex]', 0.7], ['select', 0.1], ['input:not([type=checkbox], [type=range]), textarea', 0.12],
    ['input[type=checkbox]', 0.05], ['input[type=range]', 0.03]];
  let left = r[0];
  const [selector] = kinds.find(([, share]) => (left -= share) < 0) ?? kinds[0];
  // buttons more often than cells: a grid of 169 would drown the rest
  const buttons = selector === kinds[0][0] && r[4] < 0.75 ? all('button, [role=button], summary') : [];
  const list = buttons.length ? buttons : all(selector);
  if (!list.length) return `nothing to use among ${selector.slice(0, 20)}`;
  const e = list[Math.floor(r[1] * list.length)], box = e.getBoundingClientRect();
  const name = `${e.tagName}${e.id && `#${e.id}`} "${(e.innerText || e.value || '').replace(/\s+/g, ' ').slice(0, 50)}"`;
  const tell = (...types) => { for (const type of types) e.dispatchEvent(new Event(type, { bubbles: true })); };
  if (e.tagName === 'SELECT') {
    e.selectedIndex = Math.floor(r[2] * e.options.length);
    tell('input', 'change');
    return `choose "${e.selectedOptions[0]?.text}" in ${name}`;
  }
  if (e.type === 'range') {
    e.value = +(e.min || 0) + r[2] * ((e.max || 100) - (e.min || 0));
    tell('input', 'change');
    return `slide ${name} to ${e.value}`;
  }
  if (e.matches('input:not([type=checkbox]), textarea')) {
    e.focus();
    e.value = words[Math.floor(r[2] * words.length)];
    tell('input');
    if (r[3] < 0.7) tell('change');
    if (r[3] < 0.35) e.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    return `write "${e.value}" in ${name}`;
  }
  const mouse = { bubbles: true, cancelable: true, clientX: box.left + box.width * r[2], clientY: box.top + box.height * r[3], pointerId: 1, isPrimary: true };
  const point = (...types) => { for (const type of types) e.dispatchEvent(new (type.startsWith('p') ? PointerEvent : MouseEvent)(type, mouse)); };
  point('pointerover', 'mouseover', 'pointermove', 'mousemove');
  if (r[4] > 0.9) return `point at ${name}`;
  point('pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click');
  return `click ${name}`;
}
/** In the page: words no reader should ever see. */
const nonsense = () => document.body.innerText.match(/.{0,50}(undefined|\bNaN\b|\[object Object\]|Infinity|\bnull\b).{0,50}/)?.[0];
/** A spot like those of the calls, small enough for the page to be quick, and mostly solved. */
async function openSpot() {
  const n = draw([[2, 5], [3, 4], [4, 2]]);
  const { ok } = await call(`${BASE[n]}/spot`, SPOT[n](n === 4 ? 5 : 4 + int(2)));
  if (ok && chance(0.8)) await call(`${BASE[n]}/solve`, { max_iterations: 60, target_exploit_pct: 0.5 });
}
async function openPage() {
  await send('Page.navigate', { url: site });
  await until(() => window.browser && document.readyState === 'complete');
  await fence();
}
async function usePage() {
  if (steps % 60 === 1) {
    const tab = options.tab ?? pick(TABS);
    did(`the tab ${tab}`);
    await page(tab => document.querySelector(`[data-tab="${tab}"]`).click(), tab);
  } else if (chance(0.012)) {
    await openSpot();
  } else if (chance(0.01)) {
    did('open the page again');
    await openPage();
  } else if (chance(0.02)) {
    const width = pick([390, 600, 820, 1024, 1180, 1440, 1700]);
    did(`a window ${width} wide`);
    await send('Emulation.setDeviceMetricsOverride', { width, height: 850, deviceScaleFactor: 0, mobile: false });
  } else if (chance(0.08)) {
    // one, or several faster than the page reads
    const keys = times(chance(0.4) ? 2 + int(3) : 1, () => (chance(0.15) ? pick(['Ctrl z', 'Ctrl y']) : pick(KEYS)));
    did(`the keys ${keys.join(' ')}`);
    await page(keys => {
      for (const name of keys) {
        const key = name.replace('Ctrl ', ''), code = key === 'ㄹ' ? 'KeyF' : '';
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key, code, ctrlKey: key !== name, bubbles: true, cancelable: true }));
      }
    }, keys);
  } else {
    did(await page(anything, times(6, rnd), WORDS));
  }
  await sleep(chance(0.25) ? 350 : 40);
  for (const error of errors.splice(0)) if (!/ResizeObserver loop/.test(error)) wrong(`in the page: ${error.slice(0, 900)}`, error.replace(/\d+/g, 'N').slice(0, 160));
  const words = steps % 5 === 0 && await page(nonsense);
  if (words) wrong(`the page says "${words}"`);
}

// ------------------------------------------------------------------- the run

let printed = ''; // what the server said since the last step
let over = false;
process.on('exit', () => { if (!over) console.log(`the last things done:\n   ${last.join('\n   ')}`); });
if (what !== 'api' && what !== 'page') throw new Error('say what to use at random: api or page');
await startServer(options.server, text => { printed += text; });
if (what === 'page') {
  // what the page asks in a window is answered with yes
  await startChrome(options.chrome, 1, () => send('Page.handleJavaScriptDialog', { accept: true, promptText: 'at random' }));
  await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 950, deviceScaleFactor: 0, mobile: false });
  await openSpot();
  await openPage();
}
const step = what === 'page' ? usePage : useServer;
for (const end = Date.now() + options.seconds * 1000; Date.now() < end;) {
  steps++;
  let timer;
  const patience = new Promise((_, failed) => { timer = setTimeout(() => failed(new Error('it takes over five minutes')), 300000); });
  try {
    await Promise.race([step(), patience]);
  } catch (e) {
    together = false;
    // the page may open itself again, in the middle of a look at it
    if (what === 'page' && /context|navigated/i.test(e.message)) await openPage(); else wrong(`a step failed: ${e.stack.slice(0, 500)}`);
  }
  clearTimeout(timer);
  for (const line of printed.split('\n').filter(l => /panicked|overflow/.test(l))) wrong(`the server says: ${line}`);
  printed = '';
}
over = true;
console.log(`\n${steps} steps with seed ${options.seed}: ${faults ? `${faults} went wrong` : 'nothing went wrong'}`);
process.exit(faults ? 1 : 0);
