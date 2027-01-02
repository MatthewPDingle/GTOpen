#!/usr/bin/env node
// Uses the app as a person would, on this computer's own graphics card, and says what came of it: big spots looked at
// while they are solved, STOP, saves, locks, reports, three players, the Preflop Lab.
//
//   node tools/app_check.mjs          about 20 minutes on a card with 16 GB
//   node tools/app_check.mjs quick    small spots, a few minutes; without a card too
//
//   --server PATH   the server program. Without it: target/release/gto-server, which is built first when it is not there
//
// It counts what looks wrong, what ended with an error, and on a computer with a card what did not end on it, and ends
// with 1 if there was any. The server runs in a new folder with an empty saves/ (own_app.mjs), so it touches nobody's
// solves, and shares nothing.
import { parseArgs } from 'node:util';
import { api, ask, sleep, startServer } from './own_app.mjs';

const { values: { server }, positionals } = parseArgs({ options: { server: { type: 'string' } }, allowPositionals: true });
const quick = positionals.includes('quick');
const began = Date.now();
let problems = 0;
const say = text => console.log(`${((Date.now() - began) / 1000).toFixed(1).padStart(7)}  ${text}`);
const problem = text => { problems++; say(`   PROBLEM: ${text}`); };
const step = async (name, what) => {
  say(`== ${name}`);
  try { await what(); } catch (e) { problem(e.stack.slice(0, 600)); }
};
const secs = since => (Date.now() - since) / 1000;
const near = (a, b, by) => Math.abs(a - b) <= by;
const sum = list => list.reduce((a, b) => a + b, 0);

const mac = process.platform === 'darwin'; // (a Mac leaves much to its processor, so what is solved there is no problem)
let card = false; // everything has to be solved on the card
/** The memory the server would give a solve now, in MB: a tiny river is built to ask it. */
async function room() {
  const { gpu_cap_mb, gpu_available } = await api('/api/spot', {
    board: 'Ks7h2d5c9h', range_oop: 'AA', range_ip: 'KK', starting_pot: 10, effective_stack: 10,
    rake_pct: 0, rake_cap: 0, allin_threshold: 67, add_allin: false, max_raises: 1,
    oop: Array(3).fill({ bet: '50', raise: '', donk: '' }), ip: Array(3).fill({ bet: '50', raise: '', donk: '' }),
  });
  card = gpu_available && !mac;
  return `${gpu_cap_mb} MB for a solve${card || mac ? '' : ', without a card'}`;
}

const needs = tree => (card ? `, ${tree.vram_mb.toFixed(0)} MB on the card` : '');

/** Shares that are none, or EVs that do not add up to the pot. */
function looksWrong(view, whole) {
  for (const { hands } of view.players) {
    for (const { combo, strategy, reach } of hands) {
      if (!(reach >= 0 && reach <= 1.0001)) return `${combo} is there ${reach} of the time`;
      if (strategy && (!near(sum(strategy), 1, 0.002) || strategy.some(f => !(f >= -1e-6)))) return `${combo} plays ${strategy}`;
    }
  }
  // A big tree of three: the server leaves out the EVs of the two who wait.
  if (!whole || view.ev_skipped) return '';
  const shares = view.players.map(({ hands }) => {
    const priced = hands.filter(h => h.ev != null && h.valid != null), weight = sum(priced.map(h => h.reach * h.valid));
    return weight > 1e-12 ? sum(priced.map(h => h.ev * h.reach * h.valid)) / weight : NaN;
  });
  return near(sum(shares), view.pot, Math.max(0.02, view.pot * 0.004)) ? '' : `EVs of ${shares.map(x => x.toFixed(3))} in a pot of ${view.pot}`;
}
/** How often the player at a decision takes each action. */
function shares(view) {
  const hands = view.players[view.player].hands.filter(h => h.strategy), all = sum(hands.map(h => h.reach));
  return view.actions.map((a, k) => `${a.label ?? a.kind ?? a} ${(100 * sum(hands.map(h => h.reach * h.strategy[k])) / all).toFixed(1)}%`).join(', ');
}

/** Follows a solve to its end. `stopAfter`: STOP after so many seconds, `stopAt`: once so many rounds are done. */
async function solve(at, request, { limit = 600, stopAfter, stopAt, browse = false } = {}) {
  const start = Date.now();
  await api(`${at}/solve`, request);
  let first = null, stopped = 0, s, reads = 0, slowest = 0, last = '', told = 0, phase = '';
  for (let next = 1; ;) {
    s = await api(`${at}/status`);
    const t = secs(start);
    if (first === null && s.iteration > 0) first = t;
    if (s.phase && s.phase !== phase) { phase = s.phase; say(`   ${t.toFixed(1)} s: ${phase}`); }
    if (s.state !== 'running') break;
    if (browse && t > next) {
      const asked = Date.now(), view = await api(`${at}/node`, { path: [] });
      reads++;
      slowest = Math.max(slowest, secs(asked));
      const wrong = looksWrong(view, false);
      if (wrong) problem(`while it runs ${wrong}`);
      const line = `${shares(view)} | shown ${s.shown_pct?.toFixed(2) ?? '-'}`;
      // (a look every two seconds, and told ever more seldom: a long solve would fill the screen)
      if (line !== last && t > told * 1.3) {
        say(`   ${t.toFixed(1)} s, round ${s.iteration}: ${line}`);
        [last, told] = [line, t];
      }
      next = t + 2;
    }
    if (!stopped && ((stopAfter && t > stopAfter) || (stopAt && s.iteration >= stopAt) || t > limit)) {
      if (t > limit) say(`   too long, stopped`);
      stopped = Date.now();
      await api(`${at}/stop`, {});
    }
    await sleep(100);
  }
  const time = secs(start), off = s.gaps && at.endsWith('preflop') ? `${sum(s.gaps).toFixed(4)} bb` : `${s.exploit_pct?.toFixed(3)}%`;
  say(`   ${s.state} after ${s.iteration} rounds in ${time.toFixed(1)} s, the first after ${first?.toFixed(1) ?? '?'} s; ${off}; on the ${s.gpu ? 'card' : 'processor'}${s.gpu_note ? ` (${s.gpu_note})` : ''}`
    + `${s.iters_per_sec ? `; ${(1000 / s.iters_per_sec).toFixed(0)} ms a round` : ''}${reads ? `; ${reads} looks, the slowest ${slowest.toFixed(1)} s` : ''}`);
  if (stopped) say(`   it ended ${secs(stopped).toFixed(1)} s after STOP`);
  if (s.state === 'error' || s.error) problem(s.error || 'it ended with an error');
  if (card && !s.gpu) problem('not solved on the card');
}

const row = (bet, raise = '60', donk = '') => ({ bet, raise, donk });
const wide = ['55-22,A8s-A2s,K9s-K6s,Q9s-Q6s,J9s-J7s,T8s-T7s,97s,98s,86s,87s,75s,76s,64s,65s,53s,54s,43s,AJo-A8o,KTo-K9o,QTo,QJo,JTo,T9o,98o',
  '22+,A2s+,K6s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo'];
const two = (board, more = {}) => ({
  board, range_oop: wide[0], range_ip: wide[1], starting_pot: 60, effective_stack: 970, rake_pct: 0, rake_cap: 0,
  allin_threshold: 85, add_allin: false, max_raises: 10,
  oop: [row('33'), row('75'), row('75')], ip: [row('33 75'), row('75'), row('75')], ...more,
});
const mid = ['22+,A2s+,K9s+,QTs+,JTs,T9s,98s,87s,ATo+,KJo+', '22+,A2s+,K9s+,QTs+,JTs,T9s,98s,ATo+,KTo+,QJo', '22+,A2s+,K8s+,Q9s+,J9s+,T9s,98s,ATo+,KTo+,QTo+'];
const three = (board, more = {}) => ({
  board, ranges: mid, starting_pot: 9, stacks: [60, 60, 60], sizes: [{ bet: '50', raise: '60' }, { bet: '66', raise: '60' }, { bet: '66', raise: '60' }],
  max_raises: 1, allin_threshold: 67, add_allin: false, rake_pct: 0, rake_cap: 0, seats: ['SB', 'BB', 'BTN'], ...more,
});
const huge = [
  '22-99,A2s-A9s,K2s-KTs,Q5s-QTs,J7s-JTs,T7s-T9s,96s-98s,86s-87s,75s-76s,64s-65s,53s-54s,43s,A2o-ATo,K8o-KTo,Q9o-QTo,J9o-JTo,T9o,98o',
  '22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,65s,54s,A8o+,KTo+,QTo+,JTo',
  '22-JJ,A2s-AJs,K9s-KQs,Q9s-QJs,J9s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,AJo-AQo,KJo-KQo,QJo'];
const lab = more => ({
  positions: ['UTG', 'HJ', 'CO', 'BTN', 'SB', 'BB'], stack: 100, posts: [0, 0, 0, 0, 0.5, 1], ante: 0, limp: true, open_raises: [2.5], raise_mults: [3],
  open_raises_by_seat: null, raise_mults_by_seat: null, fourbet_mults: [2.3], limper_extra: 1, caller_extra: 1, raise_mults_oop: [4], fourbet_mults_oop: [2.7],
  max_raises: 3, add_allin: false, allin_threshold: 0.3, rake_pct: 5, rake_cap: 3, no_flop_no_drop: true, realization: 'leafnet', leaf_net: 'v4', leaf_net_3p: 'v1',
  card_removal: true, folded_cards: true, ...more,
});
const check = { type: 'action', index: 0 };

let log = '';
await startServer(server, text => { log += text; });
let atStart;
await step('the card', async () => { atStart = await room(); say(`   ${atStart}`); });

let spot = two('Ks7h2d');
await step('two players: a flop with wide ranges, looked at in Browse while it is solved', async () => {
  if (quick) spot = two('Ks7h2d5c');
  const tree = await api('/api/spot', spot);
  say(`   ${tree.nodes} nodes${needs(tree)}`);
  await solve('/api', { max_iterations: 400, target_exploit_pct: 0.5 }, { browse: true });
  const view = await api('/api/node', { path: [] });
  say(`   ${shares(view)}`);
  const wrong = looksWrong(view, true);
  if (wrong) problem(wrong);
});
await step('SOLVE once more for a finer answer, and STOP', async () => {
  await solve('/api', { max_iterations: 400, target_exploit_pct: 0.25 }, { browse: true });
  await solve('/api', { max_iterations: 4000, target_exploit_pct: 0 }, { stopAfter: 3 });
});
await step('WHY, the best answer to the opponent, turn cards', async () => {
  const view = await api('/api/node', { path: [check] });
  let t = Date.now();
  const why = await ask('/api/why', { path: [check], target: 1, groups: view.players[1 - view.player].hands.map((_, i) => i % 4) });
  say(`   WHY: ${why.status} after ${secs(t).toFixed(1)} s, ${why.text.length} letters${why.status === 200 ? '' : why.text.slice(0, 200)}`);
  if (why.status !== 200) problem('no WHY');
  t = Date.now();
  await api('/api/exploit', { path: [check], exploiter: view.player });
  say(`   the best answer after ${secs(t).toFixed(1)} s`);
});
await step('SAVE and LOAD', async () => {
  const before = await api('/api/node', { path: [check] });
  let t = Date.now();
  await api('/api/save', { name: 'app check' });
  const saved = secs(t);
  t = Date.now();
  await api('/api/load', { name: 'app check' });
  const after = await api('/api/node', { path: [check] });
  say(`   saved in ${saved.toFixed(1)} s, opened in ${secs(t).toFixed(1)} s`);
  if (shares(before) !== shares(after)) say(`   ${shares(before)}  ->  ${shares(after)}`);
  await solve('/api', { max_iterations: 60, target_exploit_pct: 0.2 });
});
const deep = quick ? [check] : [check, check, { type: 'card', card: '5c' }];
await step('SOLVE from a decision on, and UNDO', async () => {
  const t = Date.now(), before = shares(await api('/api/node', { path: deep }));
  await api('/api/subgame/solve', { path: deep });
  let s;
  do { await sleep(200); s = await api('/api/subgame/status'); } while (s.state === 'running' && secs(t) < 300);
  if (s.state === 'running') { await api('/api/subgame/stop', {}); problem('it takes over five minutes'); }
  if (s.error) problem(s.error);
  say(`   ${s.state} after ${s.iteration} rounds in ${secs(t).toFixed(1)} s (${s.engine}): ${s.before_pct?.toFixed(3)}% -> ${s.subtree_exploit_pct?.toFixed(3)}%`);
  say(`   ${before}  ->  ${shares(await api('/api/node', { path: deep }))}`);
  if (!s.applied) return;
  await api('/api/subgame/undo', {});
  const again = shares(await api('/api/node', { path: deep }));
  if (again !== before) problem(`after UNDO ${again}`);
});
await step('other bet sizes', async () => {
  const t = Date.now(), answer = await ask('/api/resize', { path: deep, menus: ['33', '75', '150'] });
  if (answer.status !== 200) return say(`   refused: ${answer.text.slice(0, 200)}`);
  let s;
  do { await sleep(200); s = await api('/api/resize'); } while (s.running && secs(t) < 300);
  if (s.running) { await api('/api/resize/stop', {}); problem('it takes over five minutes'); }
  if (s.error) problem(s.error);
  say(`   ${s.rows.length} rows in ${secs(t).toFixed(1)} s: ${s.rows.map(r => `${r.menu} ${r.ev?.toFixed(3)}`).join(', ')}`);
});
await step('a lock, and solved again', async () => {
  await api('/api/spot', spot);
  await solve('/api', { max_iterations: 200, target_exploit_pct: 1 });
  await api('/api/lock', { path: [], mode: { kind: 'range', freqs: [100, 0] }, label: '' });
  await solve('/api', { max_iterations: 400, target_exploit_pct: 1 });
  const view = await api('/api/node', { path: [] });
  say(`   ${shares(view)}`);
  if (view.players[view.player].hands.some(h => h.strategy && h.reach > 0.01 && h.strategy[0] < 0.999)) problem('the lock is not kept');
});
await step(`a report of ${quick ? 'a flop' : 'three flops'}`, async () => {
  const boards = quick ? ['Ks7h2d'] : ['Ks7h2d', 'Th9h2c', '8s8d3h'];
  const t = Date.now();
  await api('/api/reports/run', { name: 'app check', boards, max_iterations: quick ? 5 : 300, target: 1, spot: { ...two('Ks7h2d'), oop: [row('33'), row('75', ''), row('75', '')], ip: [row('33'), row('75', ''), row('75', '')], max_raises: 2 } });
  let s;
  do { await sleep(300); s = await api('/api/reports/status'); } while (s.running && secs(t) < 600);
  say(`   ${s.done} of ${s.total} in ${secs(t).toFixed(1)} s ${s.error ? `ERROR ${s.error}` : ''}`);
  if (s.running || s.error || s.done !== s.total) problem('the report did not finish');
  const { flops, cpu_because } = await api('/api/reports/get', { name: 'app check' });
  if (card && flops.some(f => f.engine !== 'gpu')) problem(`not solved on the card: ${flops.filter(f => f.engine !== 'gpu').map(f => f.board)} (${cpu_because})`);
  await api('/api/reports/delete', { name: 'app check' }).catch(e => say(`   ${e.message.slice(0, 200)}`));
});

await step('three players: a turn', async () => {
  const tree = await api('/api/mw/spot', three('Qs8h3d2c'));
  say(`   ${tree.nodes} nodes${needs(tree)}`);
  await solve('/api/mw', { max_iterations: 300, target_exploit_pct: 0.3 }, { browse: true });
  const view = await api('/api/mw/node', { path: [] });
  const wrong = looksWrong(view, true);
  say(`   ${shares(view)}`);
  if (wrong) problem(wrong);
});
if (!quick) {
  await step('three players: a flop of 1.1 billion numbers, looked at in Browse', async () => {
    const tree = await api('/api/mw/spot', three('Qs8h3d'));
    say(`   ${tree.nodes} nodes, ${(tree.entries / 1e9).toFixed(2)} billion numbers${needs(tree)}`);
    await solve('/api/mw', { max_iterations: 200, target_exploit_pct: 0.5 }, { browse: true });
    const view = await api('/api/mw/node', { path: [] }), wrong = looksWrong(view, true);
    say(`   ${shares(view)}${view.ev_skipped ? `; EVs left out: ${view.ev_skipped}` : ''}`);
    if (wrong) problem(wrong);
  });
  await step('three players: a flop bigger than the card, STOP in the middle of a round', async () => {
    const { status, text } = await ask('/api/mw/spot', three('Ks7h2d', { ranges: huge, starting_pot: 80, stacks: [975, 975, 975], allin_threshold: 85, sizes: Array(3).fill({ bet: '33', raise: '100' }) }));
    // (it needs about 23 GB of the computer's own memory too)
    if (status !== 200 && /over the RAM cap/.test(text)) return say(`   left out: ${text}`);
    if (status !== 200) throw new Error(`${status} ${text}`);
    const tree = JSON.parse(text);
    say(`   ${tree.nodes} nodes, ${(tree.entries / 1e9).toFixed(2)} billion numbers${needs(tree)}`);
    await solve('/api/mw', { max_iterations: 200, target_exploit_pct: 0.5 }, { stopAt: 21, limit: 240 });
  });
  await step('a preflop game started while that flop is still stopping', async () => {
    await api('/api/preflop/spot', lab({ positions: ['CO', 'BTN', 'SB', 'BB'], posts: [0, 0, 0.5, 1] }));
    await api('/api/mw/solve', { max_iterations: 200, target_exploit_pct: 0.01 });
    await sleep(15000);
    const stop = api('/api/mw/stop', {});
    await solve('/api/preflop', { iterations: 2000, target_gap: 0.005 });
    await stop;
  });
}
await step(`Preflop Lab: ${quick ? 'three players, 25 bb' : 'six players, 100 bb'}`, async () => {
  const tree = await api('/api/preflop/spot', quick ? lab({ positions: ['BTN', 'SB', 'BB'], posts: [0, 0.5, 1], stack: 25 }) : lab());
  say(`   ${tree.nodes ?? tree.tree?.nodes ?? '?'} spots`);
  await solve('/api/preflop', { iterations: quick ? 100 : 4000, target_gap: 0.005 });
  const view = await api('/api/preflop/node', { path: [] });
  // (the shares of 169 hands for the first action, then for the next)
  const plays = Array.from({ length: 169 }, (_, h) => sum(view.actions.map((_, a) => view.strategy[a * 169 + h])));
  if (plays.some(all => !near(all, 1, 0.003))) problem(`the first player's hands play ${plays.map(all => all.toFixed(3))}`);
  await solve('/api/preflop', { iterations: 40000, target_gap: 0 }, { stopAfter: 3 });
});
await step('Preflop Lab: a tournament with prizes', async () => {
  await api('/api/preflop/spot', lab({
    positions: quick ? ['BTN', 'SB', 'BB'] : ['HJ', 'CO', 'BTN', 'SB', 'BB'], posts: quick ? [0, 0.5, 1] : [0, 0, 0, 0.5, 1], stack: 25, ante: 0.125, rake_pct: 0, rake_cap: 0,
    add_allin: true, limp: false, icm: { payouts: [50, 30, 20], field: [40, 80] },
  }));
  await solve('/api/preflop', { iterations: quick ? 100 : 2000, target_gap: 0.005 });
});
await step('SAVE and LOAD in the Preflop Lab', async () => {
  await api('/api/preflop/save', { name: 'app check' });
  await api('/api/preflop/load', { name: 'app check' });
  await solve('/api/preflop', { iterations: 200, target_gap: 0.001 });
});
await step('the card at the end', async () => say(`   ${await room()}; at the start ${atStart}`));

console.log(`\nwhat the server said:\n${log.split('\n').filter(l => l && !/COHORT_PLAN|^preflop gpu:/.test(l)).slice(-60).join('\n')}`);
if (/panicked/.test(log)) problem('the server panicked');
console.log(`\nRESULT: ${problems ? `${problems} PROBLEMS` : 'PASS'}`);
process.exit(problems ? 1 : 0);
