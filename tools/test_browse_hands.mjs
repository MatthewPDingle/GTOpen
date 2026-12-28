// The "how often" figure on the Browse tab's combo tiles (web/js/browse.js).
import assert from 'node:assert/strict';
import { Browser, cellWord, compactAction, freqPct, tileAction } from '../web/js/browse.js';

assert.equal(freqPct(0.275), '27.5%');
assert.equal(freqPct(0.012), '1.2%');
assert.equal(freqPct(0.001), '0.1%', 'the rarest action a tile lists');
assert.equal(freqPct(1), '100%', 'no "100.0%"');
assert.equal(freqPct(0.9996), '100%');
assert.equal(freqPct(0.998), '99.8%');
assert.equal(freqPct(0), '0%', 'an action a best reply never takes');
assert.equal(freqPct(undefined), '0%');

// A narrow tile has room for a compact name: the page holds both.
assert.equal(compactAction({ label: 'Bet 7.92 (33%)', kind: 'bet' }), 'Bet 33%');
assert.equal(compactAction({ label: 'Raise 12 (62%)', kind: 'raise' }), 'Raise 12');
assert.equal(compactAction({ label: 'All-in 97.5', kind: 'raise' }), 'All-in');
assert.equal(tileAction({ label: 'Check', kind: 'check' }), 'Check');
assert.equal(tileAction({ label: 'Bet 7.92 (33%)', kind: 'bet' }),
  '<span class="lab-full">Bet 7.92 (33%)</span><span class="lab-short">Bet 33%</span>');

// WHY's word in a grid cell is whole, or its short form, or not there.
assert.equal(cellWord('eq. denial', Infinity), 'eq. denial', 'a wide window has room for all');
assert.equal(cellWord('eq. denial', 9), 'denial');
assert.equal(cellWord('eq. denial', 5), '');
assert.equal(cellWord('semi-bluff', 5), 'semi');
assert.equal(cellWord('stops bluffs', 11), 'stops');
assert.equal(cellWord('value', 5), 'value');
assert.equal(cellWord('value', 4), '');
assert.equal(cellWord('', 9), '');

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

  // a colour block's tip is laid out like the reports' tips, with a plain
  // version beside it
  assert.match(strat, /data-tip="Raise 17\.90 with 2♣3♦\nHow often 1\.0%\nEV 1\.46"/, 'the plain tip');
  const tipHtml = strat.match(/data-tip-html="([^"]*)"/g).pop().replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&amp;/g, '&');
  assert.match(tipHtml, /rep-tip-heading"><b><i class="rep-tip-swatch" style="background:#0f0"><\/i>Call<\/b><span class="dim">with <span class="suit-c">2♣<\/span><span class="suit-d">3♦<\/span><\/span>/, 'the action with its colour, then the hand in its suit colours');
  assert.match(tipHtml, /How often<\/span><span>99\.0%<\/span><span class="dim">EV<\/span><span>1\.49</, 'the two numbers in a table');
  assert.equal((strat.match(/data-tip-html=/g) || []).length, 2, 'no block and no tip for an action never taken');
  const odd = Browser.prototype.handTile.call({ miniLabel: a => a.label }, { strategy: [1], evs: [0], eq: 0.5, reach: 1 }, 0, 5, true, ['#00f'],
    [{ label: 'A<b>"x', kind: 'fold' }], false, false);
  assert.doesNotMatch(odd, /data-tip(-html)?="[^"]*[<>]/, 'a label cannot break out of the tip');
  assert.match(odd, /class="hl-lab">A&lt;b&gt;&quot;x<\/span>/, 'action label is escaped in strategy tile');
  const oddEv = Browser.prototype.handTile.call({ miniLabel: a => a.label }, { strategy: [1], evs: [0], ev: 0, eq: 0.5, reach: 1 }, 0, 5, true, ['#00f'],
    [{ label: 'A<b>"x', kind: 'fold' }], false, false, false, false, evView);
  assert.match(oddEv, /class="hl-lab">A&lt;b&gt;&quot;x<\/span>/, 'action label is escaped in EV tile');
  const oddSum = Browser.prototype.summaryHtml.call({}, [[{ reach: 1, weight: 1, ev: 0, eq: 0.5, strategy: [1], evs: [0] }]],
    true, ['#00f'], [{ label: 'A<b>"x', kind: 'fold' }]);
  assert.match(oddSum, /class="lab">A&lt;b&gt;&quot;x<\/span>/, 'action label is escaped in summary');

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
