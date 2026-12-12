// What the player model's chip in the Browse LOCKS list says about trust the read (web/js/trust.js).
import assert from 'node:assert/strict';
import { trustChipLabel } from '../web/js/trust.js';

assert.equal(trustChipLabel(null, null), 'trust 100%', 'an unset dial plays as 100%');
assert.equal(trustChipLabel(0, null), 'trust 0%');
assert.equal(trustChipLabel(0.4, null), 'trust 40%');
assert.equal(trustChipLabel(0.4, { running: false, current: 6, levels: [1, 0.9, 0.8, 0.7, 0.5, 0.25, 0], points: [] }), 'trust 40%',
  'a finished sweep shows the level again');
assert.equal(trustChipLabel(1, { running: true, current: 2, levels: [1, 0.9, 0.8, 0.7, 0.5, 0.25, 0], points: [] }), 'sweeping 3/7');

console.log('test_trust_chip: ok');
