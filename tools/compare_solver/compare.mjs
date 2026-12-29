// The same spots in GTOpen and in another solver, and how far apart the answers are (docs/checked_against.md):
//   cargo build --release --manifest-path tools/compare_solver/other/Cargo.toml
//   node tools/compare_solver/compare.mjs [--server http://127.0.0.1:3737] [--target 0.1] [name of a spot ...]
// GTOpen has to be running. The spot that is open there is replaced.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cardToString } from '../../web/js/cards.js';

const args = process.argv.slice(2), only = [];
const options = { server: 'http://127.0.0.1:3737', target: 0.1, other: fileURLToPath(new URL('other/target/release/other-solver', import.meta.url)) };
while (args.length) {
  const word = args.shift();
  if (word.startsWith('--')) options[word.slice(2)] = args.shift(); else only.push(word);
}

const OPEN = { // the big blind called a raise of the button
  oop: '66-22,A8s-A2s,K9s-K5s,Q9s-Q6s,J9s-J7s,T8s+,97s+,86s+,75s+,64s+,54s,AJo-A9o,KTo+,QTo+,JTo',
  ip: '22+,A2s+,K7s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo',
};
const THREE_BET = {
  oop: 'QQ+,JJ:0.6,TT:0.4,AQs+,AJs:0.5,KQs:0.7,A5s-A3s,KJs:0.4,QJs:0.3,AKo,AQo:0.5,KQo:0.2,76s:0.3,65s:0.3',
  ip: 'JJ-55,QQ:0.5,AQs-ATs,AKs:0.3,KTs+,QTs+,J9s+,T9s,98s,87s,76s,AQo,AJo:0.5,KQo',
};
// 100 chips to a big blind, so that the other solver, which counts in whole chips, rounds next to nothing.
// Bets and raises are written as in GTOpen: "2.5x" is two and a half times the bet, "a" all-in.
const SPOTS = {
  river: { ...OPEN, board: 'Ts7h2c5dKs', pot: 2000, stack: 6000, river: ['50 100 a', '2.5x a'] },
  'river, 3-bet pot': { ...THREE_BET, board: 'QhJh4c4s9d', pot: 4000, stack: 7000, river: ['33 75 a', '50 a'] },
  turn: { ...OPEN, board: 'Td9d6hQc', pot: 2000, stack: 9000, turn: ['60 120', '2.5x'], river: ['50 100', '2.5x'] },
  'turn, rake': { ...OPEN, board: 'Td9d6hQc', pot: 2000, stack: 9000, turn: ['60 120', '2.5x'], river: ['50 100', '2.5x'], rake: 5, cap: 300 },
  'turn, 3-bet pot': { ...THREE_BET, board: 'As8s3s8d', pot: 2200, stack: 8900, turn: ['33 75', '60'], river: ['33 75 a', '60 a'] },
  'flop, 3-bet pot': { ...THREE_BET, board: 'AhTd4d', pot: 2200, stack: 8900, flop: ['33', '2.5x'], turn: ['66', '2.5x'], river: ['66 a', 'a'] },
  'flop, 3-bet pot, one suit': { ...THREE_BET, board: 'Qs8s3s', pot: 2200, stack: 8900, flop: ['33 75', '2.5x'], turn: ['66', '2.5x'], river: ['66', 'a'] },
  flop: { ...OPEN, board: 'Ks7h2d', pot: 550, stack: 9750, flop: ['33 75', '2.5x'], turn: ['75', '2.5x'], river: ['75', 'a'] },
  'flop, paired': { ...OPEN, board: '8h8d3c', pot: 550, stack: 9750, flop: ['33', '2.5x'], turn: ['75 150', '2.5x'], river: ['75', 'a'] },
};
const STREETS = ['flop', 'turn', 'river'];

async function ask(path, body) {
  const reply = await fetch(options.server + path, body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const text = await reply.text();
  if (!reply.ok) throw new Error(`${path}: ${text}`);
  return JSON.parse(text);
}

/** { gap in % of the pot, actions, sizes: what each action puts in, players: [{ hand: [weight, EV, equity, how often
 *  each action] }] } */
async function ours(spot) {
  const menus = STREETS.map(street => ({ bet: spot[street]?.[0] ?? '', raise: spot[street]?.[1] ?? '', donk: '' }));
  await ask('/api/spot', {
    board: spot.board, range_oop: spot.oop, range_ip: spot.ip, starting_pot: spot.pot, effective_stack: spot.stack,
    oop: menus, ip: menus, allin_threshold: 100, max_raises: 20, rake_pct: spot.rake ?? 0, rake_cap: spot.cap ?? 0,
  });
  await ask('/api/solve', { max_iterations: 20000, target_exploit_pct: +options.target });
  let status;
  do {
    await new Promise(done => setTimeout(done, 100));
    status = await ask('/api/status');
  } while (status.state === 'running');
  if (status.state !== 'done') throw new Error(`the solve ended as "${status.state}"${status.error ? `: ${status.error}` : ''}`);
  const view = await ask('/api/node', { path: [] });
  return {
    gap: status.exploit_pct, actions: view.actions.map(a => a.label), sizes: view.actions.map(a => (a.kind === 'bet' ? a.amount : a.kind)),
    players: view.players.map(({ hands }) => Object.fromEntries(hands.filter(h => h.reach * h.valid > 0)
      .map(h => [[h.c1, h.c2].sort((a, b) => b - a).map(cardToString).join(''), [h.reach * h.valid, h.ev, h.eq, h.strategy ?? []]]))),
  };
}

function theirs(spot, folder) {
  // a share of the pot has its % there, and sizes stand between commas
  const menu = text => (text ?? '').split(' ').filter(Boolean).map(size => (/^\d+$/.test(size) ? `${size}%` : size)).join(',');
  const lines = { ...spot, target: options.target };
  for (const street of STREETS) {
    delete lines[street];
    lines[`${street}.bet`] = menu(spot[street]?.[0]);
    lines[`${street}.raise`] = menu(spot[street]?.[1]);
  }
  const [question, answer] = ['spot.txt', 'answer.json'].map(name => join(folder, name));
  writeFileSync(question, Object.entries(lines).map(([name, value]) => `${name} = ${value}\n`).join(''));
  execFileSync(options.other, [question, answer], { stdio: 'inherit' });
  const out = JSON.parse(readFileSync(answer, 'utf8'));
  const size = action => +(/^(?:Bet|AllIn)\((\d+)\)$/.exec(action)?.[1] ?? NaN) || action.toLowerCase();
  return { ...out, gap: 100 * out.gap / spot.pot, sizes: out.actions.map(size) };
}

const sum = list => list.reduce((s, x) => s + x, 0);
/** An average over a range by the weights that came with it. */
const mean = (range, of) => sum(Object.values(range).map(h => h[0] * of(h))) / sum(Object.values(range).map(h => h[0]));

/** Refuses two answers that are not about the same thing: other bets, other hands, or hands that come up more often. */
function sameSpot(a, b) {
  const alike = (x, y) => x === y || Math.abs(x - y) <= 1; // (whole chips there)
  if (a.sizes.length !== b.sizes.length || !a.sizes.every((x, i) => alike(x, b.sizes[i]))) {
    throw new Error(`not the same actions: ${a.actions.join(', ')} and ${b.actions.join(', ')}`);
  }
  a.players.forEach((mine, p) => {
    const other = b.players[p], hands = Object.keys(other), [all, theirs] = [mine, other].map(x => sum(Object.values(x).map(h => h[0])));
    if (hands.length !== Object.keys(mine).length || hands.some(h => !mine[h])) throw new Error('not the same hands');
    const off = hands.find(h => Math.abs(mine[h][0] / all / (other[h][0] / theirs) - 1) > 1e-3);
    if (off) throw new Error(`${off} does not come up as often in both`);
  });
}

const unknown = only.filter(name => !SPOTS[name]);
if (unknown.length) throw new Error(`no spot is called "${unknown.join('", "')}". There are: ${Object.keys(SPOTS).map(name => `"${name}"`).join(', ')}`);
const folder = mkdtempSync(join(tmpdir(), 'gtopen-compare-'));
process.on('exit', () => rmSync(folder, { recursive: true })); // after an error too
console.log('| Spot | Off perfect, ours / theirs | EV out of position, ours / theirs | Apart, of the pot | Hand by hand, mean / most | First action, ours / theirs |\n|---|---|---|---|---|---|');
for (const [name, spot] of Object.entries(SPOTS)) {
  if (only.length && !only.includes(name)) continue;
  const a = await ours(spot), b = theirs(spot, folder);
  try {
    sameSpot(a, b);
  } catch (e) {
    throw new Error(`${name}: ${e.message}`);
  }
  const [mine, other] = [a, b].map(x => x.players[0]), hands = Object.keys(other);
  const ev = [mine, other].map(x => mean(x, h => h[1])), apart = h => 100 * Math.abs(mine[h][1] - other[h][1]) / spot.pot;
  const plays = x => a.actions.map((_, k) => `${(100 * mean(x, h => h[3][k])).toFixed(1)}`).join(' ');
  const by = sum(hands.map(h => other[h][0] * apart(h))) / sum(hands.map(h => other[h][0]));
  console.log(`| ${name}, ${spot.board} | ${a.gap.toFixed(3)}% / ${b.gap.toFixed(3)}% | ${ev.map(v => v.toFixed(2)).join(' / ')} | ${(100 * Math.abs(ev[0] - ev[1]) / spot.pot).toFixed(4)}% | ` +
    `${by.toFixed(2)}% / ${Math.max(...hands.map(apart)).toFixed(2)}% | ${a.actions.join(', ')}: ${plays(mine)} / ${plays(other)} |`);
}
