// The "how often" figure on the Browse tab's combo tiles (web/js/browse.js).
import assert from 'node:assert/strict';
import { Browser, freqPct } from '../web/js/browse.js';

assert.equal(freqPct(0.275), '27.5%');
assert.equal(freqPct(0.012), '1.2%');
assert.equal(freqPct(0.001), '0.1%', 'the rarest action a tile lists');
assert.equal(freqPct(1), '100%', 'no "100.0%"');
assert.equal(freqPct(0.9996), '100%');
assert.equal(freqPct(0.998), '99.8%');
assert.equal(freqPct(0), '0%', 'an action a best reply never takes');
assert.equal(freqPct(undefined), '0%');

// In the EV and EQ views a tile shows what the grid shows for that combo:
// the cell's colour and its number, not the strategy rows.
{
  const tile = (h, isActor, val, mini = false) => Browser.prototype.handTile.call(
    { miniLabel: a => a.label.toUpperCase() },
    h, 0, 5, isActor, ['#00f', '#0f0', '#f00'], acts, false, false, mini, false, val);
  const acts = [{ label: 'Fold', kind: 'fold' }, { label: 'Call', kind: 'call' }, { label: 'Raise 17.90', kind: 'raise' }];
  const h = { strategy: [0, 0.99, 0.01], evs: [0, 1.49, 1.46], ev: 1.49, eq: 0.473, reach: 1 };
  const eqView = { mode: 'eq', color: v => `eq(${v})` };
  const evView = { mode: 'ev', color: v => `ev(${v})` };

  const strat = tile(h, true, null);
  assert.match(strat, /how often/, 'STRAT keeps its rows');
  assert.match(strat, /47% eq/);

  const eq = tile(h, true, eqView);
  assert.match(eq, /background:eq\(0\.473\)/, 'the tile has the EQ colour');
  assert.match(eq, /Equity<\/span><span class="hv-num">47\.3%/);
  assert.doesNotMatch(eq, /how often|Raise 17\.90/, 'no strategy rows in EQ');
  assert.match(eq, /class="meta">EV 1\.49</, 'the small note gives the EV, not the equity twice');

  const ev = tile(h, true, evView);
  assert.match(ev, /background:ev\(1\.49\)/, 'the tile has the EV colour');
  assert.match(ev, /EV<\/span><span class="hv-num">1\.49</);
  assert.match(ev, /Raise 17\.90<\/span><span class="hl-ev">1\.46</, 'what each action is worth');
  assert.match(ev, /Fold<\/span><span class="hl-ev">0\.00</, 'every action, also one never taken');
  assert.doesNotMatch(ev, /how often|99\.0%/, 'no "how often" in EV');

  const other = tile({ ev: 2.5, eq: 0.6, reach: 1 }, false, evView);
  assert.match(other, /hv-num">2\.50</, 'the player not to act: the EV alone');
  assert.doesNotMatch(other, /hl-ev/);

  const cut = tile({ ev: null, eq: 0.6, reach: 1 }, false, evView);
  assert.match(cut, /hv-num">—</, 'an EV the solve did not work out');
  assert.doesNotMatch(cut, /background:/);

  assert.match(tile(h, true, evView, true), /RAISE 17\.90/, 'the popup uses its short labels');
}

console.log('browse hands: ok');
