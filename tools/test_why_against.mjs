// Browse's WHY, the chart in the hand popup (web/js/why_against.js): every
// line's hands in one chart, the combos of the hand weighed together, and
// the markup with its key.
import assert from 'node:assert/strict';
import { whoChart, chartHtml, lineColor, AGAINST_LEVEL } from '../web/js/why_against.js';
import { whoCell, cellLabel } from '../web/js/hand_who.js';
import { PARTS } from '../web/js/hand_why.js';
import { WHY_COLORS, WHO_COSTS, WHO_COST } from '../web/js/why.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const near = (a, b, eps = 1e-9) => assert.ok(Math.abs(a - b) < eps, `${a} vs ${b}`);
const at = label => { for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) if (cellLabel(i, j) === label) return [whoCell(i, j), 13 * i + j]; };
const cell = label => at(label)[0];
// `from` as the server lists it: one entry per part, [] for a part that is nothing
const from = byPart => PARTS.map(n => (byPart[n] ? [[], byPart[n], 0] : []));
const rows = [
  { part: 'value', label: 'Value', amount: 4.5 },
  { part: 'lost', label: 'Loses action', amount: -2.8 },
  { part: 'raised', label: 'Gets raised', amount: -0.3 },
  { part: 'rest', label: 'The rest', amount: 0.1, parts: [] },
];
// the other player holds 99 (40%), AKo (50%) and JJ (10%); shares in hundredths of a percent
const opp = { kinds: [], cells: [cell('99'), 4000, cell('AKo'), 5000, cell('JJ'), 1000] };

// ----- one combo -----
{
  // 99 calls three times in four, AKo folds four times in five, JJ always raises
  const one = { opp, weight: 1, from: from({ value: [cell('99'), 3000], lost: [cell('AKo'), 4000], raised: [cell('JJ'), 1000] }) };
  const c = whoChart([one], rows);
  // 'The rest' has no line of its own
  assert.deepEqual(c.lines.map(l => [l.part, l.label, l.gain]), [['value', 'Value', true], ['lost', 'Loses action', false], ['raised', 'Gets raised', false]]);
  near(c.lines[0].share, 0.3);
  near(c.lines[1].share, 0.4);
  near(c.lines[2].share, 0.1);
  // what is in no line: a quarter of 99, a fifth of AKo
  near(c.rest, 0.2);
  assert.equal(c.cells.length, 169);
  const nines = c.cells[at('99')[1]], ako = c.cells[at('AKo')[1]], jacks = c.cells[at('JJ')[1]];
  assert.equal(nines.label, '99');
  near(nines.held, 0.4);
  assert.deepEqual(nines.parts.map(x => +x.toFixed(6)), [0.3, 0, 0]);
  assert.deepEqual(ako.parts.map(x => +x.toFixed(6)), [0, 0.4, 0]);
  // tall goes by how much of each of the cell's combos is in the range: 99
  // (6 combos, 40%) is the fullest, AKo (12 combos, 50%) less
  near(nines.tall, 1);
  near(ako.tall, (0.5 / 12) / (0.4 / 6));
  near(jacks.tall, (0.1 / 6) / (0.4 / 6));
  assert.equal(c.cells[at('72o')[1]].held, 0);

  const html = chartHtml(c, 'HJ');
  assert.equal((html.match(/<i[ >]/g) || []).length, 169);
  assert.ok(html.includes('HJ’s range, line by line'));
  // 99: a red block over three quarters of the cell
  assert.ok(html.includes(`<i style="--h:100"><s style="left:0.0%;width:75.0%;background:${WHY_COLORS.value}"></s>99</i>`), html.match(/<i[^>]*>(<s[^>]*><\/s>)*99<\/i>/)?.[0]);
  // JJ: all of it in the palest blue, which carries the letters once more in dark
  assert.ok(new RegExp(`<i style="--h:\\d+"><s class="p" style="left:0.0%;width:100.0%;background:${WHO_COSTS.raised}"><u style="left:0%;width:100%">JJ</u></s>JJ</i>`).test(html));
  // the key: every line with its colour and share, then what is in none
  assert.ok(html.includes(`<span><b style="background:${WHO_COSTS.lost}"></b>Loses action</span><span>40%</span>`));
  assert.ok(html.includes('Little or nothing</span><span>20%</span>'));
  // a hand outside the range has no block
  assert.ok(html.includes('<i class="no">72o</i>'));
}

// ----- dark letters on a pale blue -----
{
  // a pale strip at the right of a cell: its dark letters take the whole
  // cell's room again (left -400%, five times as wide), so they stand on the
  // light ones; the red beside it carries none
  const opp1 = { kinds: [], cells: [cell('JJ'), 10000] };
  const part = whoChart([{ opp: opp1, weight: 1, from: from({ value: [cell('JJ'), 8000], raised: [cell('JJ'), 2000] }) }], rows);
  assert.ok(chartHtml(part, 'HJ').includes(`<i style="--h:100"><s style="left:0.0%;width:80.0%;background:${WHY_COLORS.value}"></s>` +
    `<s class="p" style="left:80.0%;width:20.0%;background:${WHO_COSTS.raised}"><u style="left:-400%;width:500%">JJ</u></s>JJ</i>`));
}

// ----- the combos of a hand together, by their weights -----
{
  const a = { opp, weight: 3, from: from({ value: [cell('99'), 4000] }) };
  const b = { opp, weight: 1, from: from({ value: [cell('99'), 0], lost: [cell('99'), 4000] }) };
  const c = whoChart([a, b, { weight: 5 }, null, { opp, from: from({}), weight: 0 }], rows);
  const nines = c.cells[at('99')[1]];
  near(nines.parts[0], 0.3);
  near(nines.parts[1], 0.1);
  near(c.lines[0].share, 0.3);
  // nothing to draw without a combo that has its lists
  assert.equal(whoChart([{ weight: 1 }, null], rows), null);
  assert.equal(whoChart([], rows), null);
}

// ----- a raise against a fold: its folds are one line -----
{
  const one = { opp, weight: 1, from: from({ denial: [cell('99'), 1000], bluff: [cell('AKo'), 2000], split: [cell('JJ'), 500] }) };
  const c = whoChart([one], [{ part: 'pot', label: 'Wins the pot', amount: 3 }]);
  near(c.lines[0].share, 0.35);
  assert.equal(lineColor(c.lines[0]), WHY_COLORS.pot);
}

// ----- rounded numbers never light more of a cell than the range holds -----
{
  const one = { opp, weight: 1, from: from({ value: [cell('JJ'), 600], lost: [cell('JJ'), 600] }) };
  const c = whoChart([one], rows);
  const jacks = c.cells[at('JJ')[1]];
  near(jacks.parts[0] + jacks.parts[1], 0.1);
  near(c.rest, 0.9);
}

// ----- until the numbers are in: the same block, empty, with a note -----
{
  const html = chartHtml(null, 'BB', 'Working out <it>…');
  assert.equal((html.match(/<i class="no">/g) || []).length, 169);
  assert.ok(html.includes('Working out &lt;it&gt;…'));
  assert.ok(html.includes('BB’s range, line by line'));
}

// ----- colours: a gain's own, a cost's blue, and every cost another one -----
{
  assert.equal(lineColor({ part: 'value', gain: true }), WHY_COLORS.value);
  assert.equal(lineColor({ part: 'lost', gain: false }), WHO_COSTS.lost);
  assert.equal(lineColor({ part: 'unknown', gain: false }), WHO_COST);
  const blues = Object.values(WHO_COSTS);
  assert.equal(new Set(blues).size, 4);
  for (const c of blues) assert.ok(!Object.values(WHY_COLORS).includes(c));
}

// the page asks a server that has the call
assert.ok(NEEDS_SERVER_LEVEL >= AGAINST_LEVEL);

console.log('why_against: ok');
