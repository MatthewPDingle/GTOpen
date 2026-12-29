// Two players who push or fold, in GTOpen's Preflop Lab and in the tables of HoldemResources (docs/checked_against.md):
//   get https://www.holdemresources.net/hrdata/holdemresources_hu_equilibrium.zip and unpack it into a folder
//   node tools/compare_solver/push_fold.mjs FOLDER [--server http://127.0.0.1:3737] [stack in bb ...]
// GTOpen has to be running. The preflop game that is open there is replaced.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2), stacks = [];
let server = 'http://127.0.0.1:3737', folder = '';
while (args.length) {
  const word = args.shift();
  if (word === '--server') server = args.shift(); else if (Number(word)) stacks.push(+word); else folder = word;
}
if (!stacks.length) stacks.push(2, 3, 5, 7, 10, 12, 15, 20);

/** The hands in the order of the file, which is also the Lab's, and how often each is played at a stack. */
function table(name) {
  const [head, ...rows] = readFileSync(join(folder, `holdemresources_hu_${name}.csv`), 'utf8').trim().split(/\r?\n/).map(line => line.split(',').map(s => s.trim()));
  return { hands: head.slice(1), at: stack => rows.find(row => Math.abs(row[0] - stack) < 0.001).slice(1).map(Number) };
}

async function ask(path, body) {
  const reply = await fetch(server + path, body && { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const text = await reply.text();
  if (!reply.ok) throw new Error(`${path}: ${text}`);
  return JSON.parse(text);
}

/** How often each hand takes the action, and what that earns it more than folding, in bb. */
async function decision(path, kind) {
  const [node, { evs }] = [await ask('/api/preflop/node', { path }), await ask('/api/preflop/action-evs', { path })];
  const at = node.actions.findIndex(a => a.kind === kind), fold = node.actions.findIndex(a => a.kind === 'fold');
  return Array.from({ length: 169 }, (_, i) => ({ often: node.strategy[at * 169 + i], more: evs[at * 169 + i] - evs[fold * 169 + i] }));
}

const tables = { push: table('push'), call: table('call') };
const combos = tables.push.hands.map(hand => (hand.length === 2 ? 6 : hand[2] === 's' ? 4 : 12));
const share = often => 100 * often.reduce((s, f, i) => s + f * combos[i], 0) / 1326;
console.log('| Stack | Pushed, ours / theirs | Called, ours / theirs | Hands played otherwise, and what the play is worth to them |\n|---|---|---|---|');
for (const stack of stacks) {
  await ask('/api/preflop/spot', {
    positions: ['SB', 'BB'], stack, posts: [0.5, 1], ante: 0, limp: false, open_raises: [], raise_mults: [], max_raises: 1, add_allin: true,
    card_removal: true, // as in every new game of the Preflop Lab
  });
  await ask('/api/preflop/solve', { iterations: 20000, target_gap: 0.0002, check_every: 100 });
  while ((await ask('/api/preflop/status')).state === 'running') await new Promise(done => setTimeout(done, 100));
  const found = [], shares = [];
  for (const [name, path, kind] of [['push', [], 'jam'], ['call', [1], 'call']]) {
    const mine = await decision(path, kind), other = tables[name].at(stack);
    shares.push(`${share(mine.map(h => h.often)).toFixed(2)}% / ${share(other).toFixed(2)}%`);
    mine.forEach((h, i) => {
      if (Math.abs(h.often - other[i]) > 0.05) found.push(`${tables[name].hands[i]} ${name} ${(100 * h.often).toFixed(0)}% / ${(100 * other[i]).toFixed(0)}%, ${h.more.toFixed(4)} bb`);
    });
  }
  console.log(`| ${stack} bb | ${shares.join(' | ')} | ${found.join('; ') || 'none'} |`);
}
