// What the player model's chip in the Browse LOCKS list says about trust the read (web/js/trust.js).
import assert from 'node:assert/strict';
import { initTrust, trustChipLabel } from '../web/js/trust.js';

assert.equal(trustChipLabel(null, null), 'trust 100%', 'an unset dial plays as 100%');
assert.equal(trustChipLabel(0, null), 'trust 0%');
assert.equal(trustChipLabel(0.4, null), 'trust 40%');
assert.equal(trustChipLabel(0.4, { running: false, current: 6, levels: [1, 0.9, 0.8, 0.7, 0.5, 0.25, 0], points: [] }), 'trust 40%',
  'a finished sweep shows the level again');
assert.equal(trustChipLabel(1, { running: true, current: 2, levels: [1, 0.9, 0.8, 0.7, 0.5, 0.25, 0], points: [] }), 'sweeping 3/7');

// The same readout can come from two different spots. Switching to cash
// must restore its units, even if the amount and trust level did not change.
{
  globalThis.document = globalThis.window = { addEventListener() {} };
  const panel = {
    classList: { add() {}, remove() {}, contains() { return false; } },
    querySelector: () => ({ addEventListener() {} }), querySelectorAll: () => [],
  };
  const dial = initTrust(panel, { villain: () => 1, posLabel: p => ['BB', 'BTN'][p] });
  const trust_readout = { trust: 0.5, hero_ev_vs_read: -0.12, villain_best_response_ev: 1.5 };
  dial.toggle();
  dial.update({ trust_readout, spot_request: { starting_pot: 10, icm: { payouts: [50, 50] } } });
  assert.match(panel.innerHTML, /-0\.12.*ICM bb equivalents at 50%/);
  for (const game of [{ side_gains: [[1, -1], [-1, 1]] }, { seven_deuce: { gain: 15, pay: 5 } }]) {
    dial.update({ trust_readout, spot_request: { starting_pot: 10, ...game } });
    assert.match(panel.innerHTML, /bb including the side game at 50%/);
  }
  dial.update({ trust_readout, spot_request: { starting_pot: 10, icm: { payouts: [1] } } });
  assert.match(panel.innerHTML, /chips at 50%/);
  assert.doesNotMatch(panel.innerHTML, /ICM bb/);
  dial.update({ state: 'done', refining: true, spot_request: { starting_pot: 10 } });
  assert.match(panel.innerHTML, /class="trust-slider"[^>]*disabled/);
  assert.match(panel.innerHTML, /class="btn ghost sm trust-sweep"[^>]*disabled/);
  dial.update({ state: 'done', refining: false, spot_request: { starting_pot: 10 } });
  assert.doesNotMatch(panel.innerHTML, /class="trust-slider"[^>]*disabled/);
}

console.log('test_trust_chip: ok');
