// What Setup says of the engine, before a solve and while it starts: the top
// bar, the line under SOLVE and the one with the memory must not contradict
// each other.
// node tools/test_engine_words.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fourComputeText } from '../web/js/four_players.js';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const part = name => { const at = app.indexOf(`function ${name}(`), end = app.indexOf('\n}\n', at) + 3; assert.ok(at > 0 && end > at, name); return app.slice(at, end); };
const page = { state: { built: true }, fourComputeText, solveLeft: () => '' };
const code = ['gpuPlanText', 'memSummary', 'computeText', 'gpuStarting', 'accuracyText', 'andLeft', 'engineToken', 'stripStateInfo'].map(part).join('\n');
const { memSummary, computeText, stripStateInfo } = new Function('page', `with (page) { ${code} return { memSummary, computeText, stripStateInfo }; }`)(page);
/** The top bar (the line under SOLVE starts the same) and the end of the line below. */
const says = st => { page.state.status = st; return [stripStateInfo().text, computeText(st)]; };

const flop = { nodes: 1269243, arena_mb: 1400, tree_mb: 100, vram_mb: 6240, gpu_min_mb: 0, gpu_cap_mb: 26300, gpu_available: true };
const start = { state: 'running', solves: 1, iteration: 0, iters_per_sec: 0, gpu: false, gpu_note: '', tree: flop };

// ----- a tree that the GPU may take -----
assert.match(memSummary(flop), / · GPU memory up to about 6\.24 GB · fits the GPU \(26\.3 GB free\)$/);
// no engine is named before one has it, on SOLVE once more too
assert.deepEqual(says(start), ['iter 0', 'starting GPU…']);
assert.deepEqual(says({ ...start, iteration: 120 }), ['iter 120', 'starting GPU…']);
assert.deepEqual(says({ ...start, gpu: true }), ['GPU · iter 0', '⚡ computing on GPU']);
assert.deepEqual(says({ ...start, gpu: true, iteration: 12, iters_per_sec: 9 }), ['GPU · iter 12', '⚡ computing on GPU']);
// it did not get it after all
const note = 'Solving on the CPU: the tree needs 5496 MB of GPU memory, 4100 MB may be used';
assert.deepEqual(says({ ...start, gpu_note: note }), ['CPU · iter 0', `△ ${note}`]);
// three players with "Solve on CPU": known at once, and from an older server from the first round on
const three = { ...flop, hands: [200, 200, 200] };
assert.deepEqual(says({ ...start, tree: three, cpu: true }), ['CPU · iter 0', 'computing on CPU']);
assert.deepEqual(says({ ...start, tree: three, cpu: false }), ['iter 0', 'starting GPU…']);
assert.deepEqual(says({ ...start, tree: three, iteration: 3, iters_per_sec: 4.2 }), ['CPU · iter 3', 'computing on CPU']);
// four players have their engine before they start
assert.deepEqual(says({ ...start, tree: { ...flop, hands: [9, 9, 9, 9] } }), ['CPU · iter 0', 'computing on CPU']);

// ----- no GPU, or a tree that is the CPU's -----
const none = { ...flop, gpu_available: false, gpu_cap_mb: 20000 };
assert.match(memSummary(none), / · no GPU in use: solves on the CPU$/);
assert.deepEqual(says({ ...start, tree: none }), ['CPU · iter 0', 'computing on CPU']);
// three players: the server says what a card would need, and a budget, without one
assert.match(memSummary({ ...none, hands: [160, 119, 71], vram_mb: 8968, gpu_min_mb: 1984 }), / · no GPU in use: solves on the CPU$/);

// ----- too big for the GPU: said before the solve, in the same words on every machine -----
const TOO_BIG = / · GPU memory up to about 34\.38 GB · too big for the GPU \(23\.8 GB free\): solves on the CPU$/;
const big = { ...flop, vram_mb: 34380, gpu_min_mb: 34380, gpu_cap_mb: 23780 };
assert.match(memSummary(big), TOO_BIG);
// (a Mac's GPU takes the whole tree or none of it, so its server knows by now)
const bigOnMac = { ...big, gpu_available: false };
assert.match(memSummary(bigOnMac), TOO_BIG);
assert.deepEqual(says({ ...start, tree: bigOnMac }), ['CPU · iter 0', 'computing on CPU']);

console.log('words for the engine: ok');
