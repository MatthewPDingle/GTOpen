// node tools/test_preflop_sites.mjs
import assert from 'node:assert/strict';
import { SITES, SITE_SCENARIOS, capInBb, siteScenarios } from '../web/js/preflop_sites.js';
import { blindPosts } from '../web/js/preflop_blinds.js';
import { straddleConfig, straddleSummary } from '../web/js/preflop_straddle.js';
import { scenarioRakeType } from '../web/js/preflop_rake.js';
import { positionsFor } from '../web/js/seat_names.js';

const of = site => SITE_SCENARIOS.filter(s => s.site === site);
const named = name => SITE_SCENARIOS.find(s => s.name === name);

// --- six sites, CoinPoker first (its scenarios were the first ones built in)
assert.deepEqual(SITES.map(s => s.site), ['CoinPoker', 'GGPoker', 'PokerStars', 'WPT Global', 'iPoker', 'Winamax']);
assert.equal(SITE_SCENARIOS.length, SITES.reduce((n, s) => n + s.rows.length, 0));
assert.equal(new Set(SITE_SCENARIOS.map(s => s.name)).size, SITE_SCENARIOS.length, 'no two scenarios share a name');

// --- the CoinPoker scenarios keep the names and numbers they had before
// this file took them over: a scenario somebody saved under one of these
// names still replaces it
assert.deepEqual(of('CoinPoker').map(s => s.name), [
  'CoinPoker NL2 6-max 100bb: 5%, 10 cap rake', 'CoinPoker NL5 6-max 100bb: 5%, 10 cap rake',
  'CoinPoker NL10 6-max 100bb: 5%, 10 cap rake', 'CoinPoker NL25 6-max 100bb: 5%, 8 cap rake',
  'CoinPoker NL50 6-max 100bb: 5%, 8 cap rake', 'CoinPoker NL100 6-max 100bb: 5%, 5 cap rake',
  'CoinPoker NL200 6-max 100bb: 5%, 3 cap rake', 'CoinPoker NL500 6-max 100bb: 5%, 1.6 cap rake',
]);
assert.deepEqual(of('CoinPoker').map(s => s.ante), [0, 0, 0, 0.24, 0.24, 0.24, 0.24, 0.24]);
const { site: _site, ...nl25 } = named('CoinPoker NL25 6-max 100bb: 5%, 8 cap rake');
assert.deepEqual(nl25, {
  name: 'CoinPoker NL25 6-max 100bb: 5%, 8 cap rake', smallBlind: 0.1, bigBlind: 0.25,
  players: 6, stack: 100, opens: '2', mult: '3', maxRaises: 4, jamPct: 33,
  callerMoney: true, multOop: '3.5', laterMult: '3', laterOop: '3.5',
  limp: true, allin: true, ante: 0.24, rakePct: 5, rakeCap: 8, rakeType: 'gg',
});

// --- a cap is the site's amount in big blinds, without the dust of dividing cents
assert.equal(capInBb(0.2, 0.02), 10);
assert.equal(capInBb(2.75, 2), 1.375);
// GGPoker gives its high-stakes caps in big blinds: 1.6 at $2/$5, 1 at $5/$10
assert.deepEqual(of('GGPoker').slice(-2).map(s => s.rakeCap), [1.6, 1]);
// PokerStars: one dollar at the three lowest stakes, 4.5% at $0.10/$0.25 and $5/$10
assert.deepEqual(of('PokerStars').map(s => s.rakeCap), [50, 20, 10, 8, 4, 2.5, 1.375, 0.6, 0.3]);
assert.deepEqual(of('PokerStars').map(s => s.rakePct), [5, 5, 5, 4.5, 5, 5, 5, 5, 4.5]);
assert.equal(named('PokerStars NL200 6-max 100bb: 5%, 1.38 cap rake').rakeCap, 1.375, 'the name rounds, the game does not');
assert.deepEqual(of('WPT Global').map(s => s.rakeCap), [6, 6, 6, 4, 4, 4, 2, 2, 2]);
assert.deepEqual(of('iPoker').map(s => s.rakeCap), [25, 10, 20, 10, 6, 4, 2, 1, 0.4]);
assert.deepEqual(of('Winamax').map(s => s.rakeCap), [20, 20, 15, 10, 6, 3, 1.5, 0.6, 0.3]);

// --- only GG Network's rule rakes a pot that ends before the flop
assert.deepEqual(SITES.map(s => scenarioRakeType(siteScenarios(s)[0])), ['gg', 'gg', 'noflop', 'noflop', 'noflop', 'noflop']);

// --- every scenario is a game the form can build
for (const s of SITE_SCENARIOS) {
  for (const key of ['players', 'stack', 'opens', 'mult', 'maxRaises', 'limp', 'allin', 'jamPct', 'ante', 'rakePct', 'rakeCap']) {
    assert.notEqual(s[key], undefined, `${s.name}: ${key}`);
  }
  assert.ok(s.smallBlind < s.bigBlind && s.smallBlind / s.bigBlind > 0.399, s.name);
  assert.ok(s.rakePct > 0 && s.rakePct < 10 && s.rakeCap > 0, s.name);
  assert.ok(s.ante >= 0 && s.ante <= 0.5, s.name);
  const positions = positionsFor(s.players);
  const posts = blindPosts(positions, s); // throws on a straddle the table cannot have
  const last = Math.max(...posts);
  assert.ok(Number(s.opens) >= 2 * last, `${s.name}: the open is a legal raise`);
}

// --- WPT Global's usual table: eight seats, the first one straddles 2 bb,
// every seat pays an ante of one small blind
const wpt = named('WPT Global NL100 8-max 100bb: 4%, 4 cap rake');
const eight = positionsFor(8);
assert.deepEqual(blindPosts(eight, wpt), [2, 0, 0, 0, 0, 0, 0.5, 1]);
assert.deepEqual(straddleConfig(eight, wpt), { utg_straddle: true });
assert.equal(straddleSummary(eight, wpt), 'UTG posts 2 bb · UTG1 acts first · minimum open 4 bb');
assert.equal(wpt.ante, 0.5);
assert.equal(named('WPT Global NL5 8-max 100bb: 4%, 6 cap rake').ante, 0.4, '$0.02 at $0.02/$0.05');
assert.equal(wpt.limp, false, 'eight seats with limps is a game of millions of nodes');
for (const s of SITE_SCENARIOS.filter(s => s.site !== 'WPT Global')) {
  assert.equal(s.straddle, undefined, s.name);
  assert.equal(s.limp, true, s.name);
}

console.log('preflop sites: ok');
