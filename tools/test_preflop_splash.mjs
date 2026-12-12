import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { SPLASH_ICM_TIP, createSplashBox, sameSplash, splashAmount, splashConfig, usesSplash } from '../web/js/preflop_splash.js';

// No splash builds the config it always did: no new key at all.
assert.deepEqual(splashConfig('0'), {});
assert.deepEqual(splashConfig(''), {});
assert.deepEqual(splashConfig(-3), {});
assert.deepEqual(splashConfig('x'), {});
assert.deepEqual(splashConfig(undefined), {});
// A splash is one amount in bb.
assert.deepEqual(splashConfig('10'), { splash: 10 });
assert.deepEqual(splashConfig(2.5), { splash: 2.5 });
assert.equal(usesSplash(splashConfig(10)), true);
assert.equal(usesSplash({ splash: 0 }), false);
assert.equal(usesSplash({}), false);
assert.equal(usesSplash(null), false);
assert.equal(splashAmount('7'), 7);
assert.equal(splashAmount(Infinity), 0);

// Scenarios saved before the box existed have no `splash`: none.
assert.equal(sameSplash({}, { splash: 0 }), true);
assert.equal(sameSplash({ splash: 10 }, { splash: 10 }), true);
assert.equal(sameSplash({}, { splash: 10 }), false);
assert.equal(sameSplash({ splash: 5 }, { splash: 10 }), false);

// The form's box, with a stand-in for the input and its label.
function fakeInput(value, tip) {
  const classes = new Set();
  const label = {
    dataset: tip === undefined ? {} : { tip },
    classList: { add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c) },
  };
  return { value, disabled: false, closest: () => label, label, classes };
}
const input = fakeInput('10', 'What a splash is.');
const box = createSplashBox(input);
assert.equal(box.amount(), 10);
assert.deepEqual(box.config(), { splash: 10 });

// Tournament payouts on: the box shows 0, greyed, and says why; no splash is sent.
box.hold(true);
assert.equal(input.value, '0');
assert.equal(input.disabled, true);
assert.ok(input.classes.has('pfl-off'));
assert.equal(input.label.dataset.tip, SPLASH_ICM_TIP);
assert.deepEqual(box.config(), {});
// the amount the user typed is still theirs (a scenario saved now keeps it)
assert.equal(box.amount(), 10);
box.hold(true); // again: nothing is lost
assert.equal(box.amount(), 10);
// a scenario loaded while held changes the kept amount, not the greyed 0
box.set(4);
assert.equal(input.value, '0');
assert.equal(box.amount(), 4);

// Payouts off: the amount and the tooltip come back.
box.hold(false);
assert.equal(input.value, '4');
assert.equal(input.disabled, false);
assert.ok(!input.classes.has('pfl-off'));
assert.equal(input.label.dataset.tip, 'What a splash is.');
assert.equal('splashTip' in input.label.dataset, false);
assert.deepEqual(box.config(), { splash: 4 });
box.hold(false); // again: no change
assert.equal(input.value, '4');

// Filling from a scenario or a loaded game, older ones included.
box.set(undefined);
assert.equal(input.value, '0');
assert.deepEqual(box.config(), {});
box.set(12.5);
assert.equal(input.value, '12.5');

// The form has the box and the lab reads it.
const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
assert.match(html, /Splash \(bb\) <input id="pfl-splash" type="number" value="0" min="0"/);
const lab = readFileSync(new URL('../web/js/preflop_lab.js', import.meta.url), 'utf8');
assert.ok(lab.includes('...splashBox.config()'));
assert.ok(lab.includes('splash: splashBox.amount()'));
assert.ok(lab.includes("k === 'splash' ? sameSplash(s, cur)"));
assert.ok(readFileSync(new URL('../web/js/app.js', import.meta.url), 'utf8').includes("splash: $('pfl-splash')"));
console.log('Splash amounts, tournament payouts, loaded games and older scenarios passed.');
