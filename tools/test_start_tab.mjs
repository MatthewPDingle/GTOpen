// node tools/test_start_tab.mjs
import assert from 'node:assert/strict';
import { startTab, TABS, DEFAULT_TAB } from '../web/js/start_tab.js';

assert.equal(DEFAULT_TAB, 'preflop');

// a fresh open lands on the Preflop Lab, whatever was open before and
// whether or not a solve is held
for (const saved of [undefined, null, ...TABS]) {
  for (const hasTree of [false, true]) {
    assert.equal(startTab({ navType: 'navigate', saved, hasTree }), 'preflop');
    assert.equal(startTab({ navType: 'back_forward', saved, hasTree }), 'preflop');
    assert.equal(startTab({ navType: undefined, saved, hasTree }), 'preflop');
  }
}

// a refresh keeps the tab
assert.equal(startTab({ navType: 'reload', saved: 'setup', hasTree: false }), 'setup');
assert.equal(startTab({ navType: 'reload', saved: 'reports', hasTree: false }), 'reports');
assert.equal(startTab({ navType: 'reload', saved: 'browse', hasTree: true }), 'browse');
assert.equal(startTab({ navType: 'reload', saved: 'preflop', hasTree: true }), 'preflop');
// ...but not an empty Browse, and not a tab that does not exist
assert.equal(startTab({ navType: 'reload', saved: 'browse', hasTree: false }), 'preflop');
assert.equal(startTab({ navType: 'reload', saved: 'solve', hasTree: true }), 'preflop');
assert.equal(startTab({ navType: 'reload', saved: null, hasTree: true }), 'preflop');

// a link to a Browse node opens Browse when there is a tree to browse
assert.equal(startTab({ navType: 'navigate', deepLink: true, hasTree: true }), 'browse');
assert.equal(startTab({ navType: 'reload', saved: 'setup', deepLink: true, hasTree: true }), 'browse');
assert.equal(startTab({ navType: 'navigate', deepLink: true, hasTree: false }), 'preflop');
assert.equal(startTab({ navType: 'reload', saved: 'setup', deepLink: true, hasTree: false }), 'setup');

assert.equal(startTab(), 'preflop');
console.log('start tab: ok');
