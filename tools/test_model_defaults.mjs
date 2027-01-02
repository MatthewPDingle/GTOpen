// node tools/test_model_defaults.mjs
import assert from 'node:assert/strict';
import { adaptiveFrom } from '../web/js/model_defaults.js';

// a model without measured raise corrections leaves big raises to the solver
assert.equal(adaptiveFrom(undefined), 0.25);
assert.equal(adaptiveFrom({ vpip: 25 }), 0.25);
assert.equal(adaptiveFrom({ dataset: { rows: [] } }), 0.25);
assert.equal(adaptiveFrom({ dataset: { raise_tilts: {} } }), 0.25);
// one that has them answers every raise itself
assert.equal(adaptiveFrom({ dataset: { raise_tilts: { raise: [0] } } }), null);
// and so does one that knows the whole spot
assert.equal(adaptiveFrom({ dataset: { spot_rule: { hidden: 1, rank: 1, weights: [] } } }), null);

console.log('model defaults: ok');
