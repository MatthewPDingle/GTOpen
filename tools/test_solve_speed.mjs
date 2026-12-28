// The SPEED box: a new tree does not keep the speed of the solve before.
// REBUILD & SOLVE on a river is done before the page looks again, and the
// status it asked for after the build is dropped when the solve has started
// by then.
// node tools/test_solve_speed.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const app = readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8');
const part = name => { const at = app.indexOf(name), end = app.indexOf('\n}\n', at) + 3; assert.ok(at > 0 && end > at, name); return app.slice(at, end); };
const box = { textContent: '2400' }, other = { classList: { contains: () => false } };
const page = {
  $: id => (id === 'ips-now' ? box : other), state: {}, browser: { reset() {}, setPositions() {} }, editor: { settle() {} }, localStorage: { setItem() {} },
  api: { buildSpot: async () => ({}) }, currentSpotRequest: () => ({ range_oop: 'AA', range_ip: 'KK' }),
  positionsReady: null, ipsPrev: null, ipsEma: null, labCheckedFor: null,
};
for (const name of ['refreshSession', 'clearError', 'toast', 'pollStatus', 'isThreeWay', 'spotFingerprint', 'positionNames']) page[name] = () => {};
page.reportError = e => { throw e; };
const buildTree = new Function('page', `with (page) { ${part('function updateIps')} ${part('async function buildTree')} return buildTree; }`)(page);
assert.equal(await buildTree(), true);
assert.equal(box.textContent, '—');

console.log('speed of a new tree: ok');
