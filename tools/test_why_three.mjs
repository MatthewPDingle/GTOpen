// WHY with three players (web/js/why_three.js): from the server's split, by
// who stays in after the bet, to the colours, the rows and the words. Plus
// the Browse side: what is asked, what is drawn and what cannot be split.
import assert from 'node:assert/strict';
import { WAYS, WAY_COLORS, readSplit, waysKey, wayWord, splitStory, wayText, wayRows, splitCombos, splitRows,
  amount, lastLine, lockNote, oftenText, unsolvedNote } from '../web/js/why_three.js';
import { GROUPS, storyGroup, verbsOf, percents } from '../web/js/why.js';
import { classify } from '../web/js/classify.js';
import { cardFromString, comboIndex, cellInfo } from '../web/js/cards.js';
import { setSpotPlayers } from '../web/js/api.js';
import { Browser } from '../web/js/browse.js';

const near = (a, b, msg) => assert.ok(Math.abs(a - b) < 1e-9, `${msg || ''}: ${a} vs ${b}`);
const G = key => GROUPS.findIndex(g => g[0] === key);
const cards = s => s.match(/../g).map(cardFromString);
const nameOf = p => ['SB', 'BB', 'BTN'][p];

// ----- a reply as the server writes it: BTN bets into two, or into BB alone -----
const FOUR = [{ folds: [0, 1], stays: [] }, { folds: [0], stays: [1] }, { folds: [1], stays: [0] }, { folds: [], stays: [0, 1] }];
const TWO = [{ folds: [1], stays: [] }, { folds: [], stays: [1] }];
const goes = (often, ev, base_ev, over = {}) =>
  ({ often, ev, base_ev, gain: often * (ev - base_ev), raised: 0, ahead: 0, ties: 0, folds_better: 0, kinds: [], ...over });
const hand = (combo, reach, freq, groups) => {
  const [c1, c2] = cards(combo);
  return { combo, c1, c2, reach, freq, base_freq: 1 - freq, gain: groups.length ? groups.reduce((s, g) => s + g.gain, 0) : null, groups };
};
const reply = (groups, hands) => ({ player: 2, base: 0, target: 1, actions: ['Check', 'Bet 4 (50%)'], groups, hands, iteration: 100 });

// a set, that gives up a bigger pot when both fold; a bluff; a hand that
// checks; and one that goes with no holdings of the others
const SET = hand('4h4d', 1, 1, [
  goes(0.4, 8, 12, { folds_better: 0, kinds: [[0, G('ace_high'), 0.95], [0, G('underpair'), 0.05], [1, G('underpair'), 0.45], [1, G('ace_high'), 0.25], [1, G('gutshot'), 0.15], [1, G('no_made'), 0.08], [1, G('fd'), 0.07]] }),
  goes(0.3, 16, 12, { ahead: 0.9, raised: 0.1, kinds: [[0, G('ace_high'), 1], [1, G('top_pair'), 0.75], [1, G('set'), 0.2], [1, G('fd'), 0.05]] }),
  goes(0.2, 13, 9, { ahead: 0.996, ties: 0.004, raised: 0.02, kinds: [[0, G('top_pair'), 1]] }),
  goes(0.1, 14, 13, { ahead: 0.8, raised: 0.3, kinds: [[0, G('fd'), 0.6], [0, G('top_pair'), 0.4], [1, G('top_pair'), 1]] }),
]);
const BLUFF = hand('6s5s', 1, 0.5, [
  goes(0.4, 8, 2, { ahead: 0, folds_better: 1, kinds: [[0, G('ace_high'), 1], [1, G('ace_high'), 1]] }),
  goes(0.3, -1, 3, { ahead: 0.03, ties: 0.12, folds_better: 0.6, kinds: [[1, G('top_pair'), 1]] }),
  goes(0.29996, 0, 4, { kinds: [[0, G('top_pair'), 1]] }),
  { ...goes(0.00004, 0, 0), ev: null, base_ev: null },
]);
const CHECK = hand('AhKd', 2, 0, [goes(0.6, 8, 9), goes(0.4, 3, 4), goes(0, 0, 0), goes(0, 0, 0)]);
const NONE = hand('9h9d', 1, 0, []);
const four = readSplit(reply(FOUR, [SET, BLUFF, CHECK, NONE]), nameOf);
const two = readSplit(reply(TWO, [hand('4h4d', 1, 1, [goes(0.4, 8, 12), goes(0.6, 16, 12, { ahead: 0.9 })])]), nameOf);

// ----- the names -----
assert.deepEqual(four.ways.map(w => w.label), ['Both fold', 'Heads-up with BB', 'Heads-up with SB', 'Three-way']);
assert.deepEqual(four.ways.map(w => w.when), ['when both fold', 'heads-up with BB', 'heads-up with SB', 'three-way']);
assert.deepEqual(four.parts.map(four.label), ['Both fold', 'Heads-up', 'Three-way']);
// one of the two was out before the bet: only the other has a name to give
assert.deepEqual(two.ways.map(w => w.label), ['BB folds', 'BB stays']);
assert.deepEqual(two.ways.map(w => w.when), ['when BB folds', 'when BB stays']);
assert.deepEqual(two.parts, ['folds', 'one']);
assert.deepEqual(waysKey(four).map(k => `${k.label}: ${k.note}`),
  ['Both fold: the pot is won at once', 'Heads-up: one of them stays in', 'Three-way: both stay in']);
assert.deepEqual(waysKey(two).map(k => `${k.label}: ${k.note}`), ['BB folds: the pot is won at once', 'BB stays: calls or raises']);
assert.deepEqual([...WAYS, null].map(p => wayWord(p, four)), ['both fold', 'heads-up', '3-way', '']);
assert.deepEqual(['folds', 'one'].map(p => wayWord(p, two)), ['BB folds', 'BB stays']);
assert.equal(new Set(WAYS.map(n => WAY_COLORS[n])).size, 3);
assert.equal(four.hands[3].parts, null, 'a hand nothing can be said about');
assert.equal(readSplit(null, nameOf).hands.length, 0, 'an empty reply is not a crash');

// ----- the sums: exactly what the bet earns more -----
{
  const [set, bluff] = four.hands;
  const one = splitStory([set], four);
  near(one.net, SET.gain, 'a hand by itself');
  near(one.gains, 0.3 * 4 + 0.2 * 4 + 0.1);
  near(one.costs, -1.6);
  near(one.ev - one.base_ev, SET.gain, 'the last line of the popup adds up too');
  assert.equal(one.main, 'one');
  near(one.shares.one, 2 / 2.1);
  near(one.shares.folds, 0, 'a way that costs colours nothing');
  // together: by how often each bets, the bars by what every hand gains itself
  const both = splitStory([set, bluff], four);
  near(both.bet, 0.75);
  near(both.net, (SET.gain * 1 + BLUFF.gain * 0.5) / 1.5);
  near(both.ways[0].gain, (-1.6 + 0.5 * 2.4) / 1.5);
  assert.ok(both.ways[0].gain < 0 && both.shares.folds > 0.3, 'the bluff gains when both fold, whatever the set loses');
  near(WAYS.reduce((s, n) => s + both.shares[n], 0), 1);
  near(both.ways.reduce((s, w) => s + w.often, 0), 1);
  // what they hold: by how often each hand sees it
  near(both.ways[1].kinds.find(k => k[1] === G('top_pair'))[2], (0.3 * 0.75 + 0.5 * 0.3) / (1.5 * 0.3));
  near(both.ways[1].ahead, (0.9 + 0.5 * 0.03) / 1.5);
  assert.equal(splitStory([four.hands[3]], four).any, false);
  assert.equal(splitStory([], four).main, null);
  // a hand that never bets is read as it comes
  near(splitStory([four.hands[2]], four).net, -1);
}

// ----- the words -----
{
  const text = (h, k) => wayText(splitStory([h], four).ways[k], nameOf);
  const [set, bluff] = four.hands;
  assert.equal(text(set, 0), 'No better hand folds. SB folds ace high; BB folds mostly underpairs, ace high and gutshots.');
  assert.equal(text(set, 1), 'Ahead 90% of the time. BB has top pair and sets. BB raises 10% of the time.');
  assert.equal(text(set, 2), 'Ahead every time. SB has top pair.', 'what happens too seldom is not named');
  assert.equal(text(set, 3), 'Ahead of both 80% of the time. SB has flush draws and top pair; BB has top pair. Somebody raises 30% of the time.');
  assert.equal(text(bluff, 0), 'A better hand folds every time. SB folds ace high; BB folds ace high.');
  assert.equal(text(bluff, 1), 'Ahead 3% of the time, level 12%. BB has top pair. SB folds a better hand 60% of the time.');
  assert.equal(text(bluff, 2), 'Never ahead. SB has top pair.');
  // the rows leave out what never happens
  assert.deepEqual(wayRows(splitStory([bluff], four), nameOf).map(r => r.label), ['Both fold', 'Heads-up with BB', 'Heads-up with SB']);
  const widths = wayRows(splitStory([set], four), nameOf).map(r => +r.width.toFixed(3));
  assert.deepEqual(widths, [1, 0.75, 0.5, 0.063], 'a cost has its bar too');
}

// ----- how often, in whole percents that add up -----
assert.equal(oftenText(splitStory([four.hands[0]], four), four, 'bet'),
  'After the bet both fold 40% of the time, one stays in 50% and both stay in 10%.');
assert.equal(oftenText(splitStory(two.hands, two), two, 'raise'), 'After the raise BB folds 40% of the time.');
assert.equal(percents([0.335, 0.335, 0.33]).reduce((s, n) => s + n, 0), 100);

// ----- which of the two earns more -----
{
  const v = { ...verbsOf({ label: 'Bet 4 (50%)', kind: 'bet' }, { label: 'Check', kind: 'check' }), other: 'SB and BB' };
  const line = (bet, gains, net) => lastLine({ bet, gains, net }, 'JTo', v);
  assert.equal(line(1, 1, 0.5), 'Betting is better, so JTo always bets.');
  assert.ok(line(0.4, 1, 0.01).startsWith('Betting and checking earn JTo the same, so it does both.'));
  assert.equal(line(0.02, 1, -0.5), 'Checking is better, so JTo checks.');
  assert.equal(line(0.17, 0.3, -0.12), 'Checking is better by 0.12, though JTo bets 17% of the time.');
  // a gap that is a small part of a raise's gains can still be a lot of the pot
  const raise = { ...verbsOf({ label: 'Raise 80', kind: 'raise' }, { label: 'Call 13.5', kind: 'call' }), other: 'BB', pot: 30 };
  assert.equal(lastLine({ bet: 0.17, gains: 20, net: 1.19 }, 'T9s', raise), 'Raising is better for the T9s combos that do it.');
  assert.ok(lastLine({ bet: 0.17, gains: 20, net: 0.2 }, 'T9s', raise).startsWith('Raising and calling earn T9s the same'));
  // a hand that always folds has no use for either
  const folds = net => lastLine({ bet: 0.01, gains: 20, net, fold: 0.99 }, 'J9s', raise);
  assert.equal(folds(11), 'Folding is best, so J9s always folds. Raising is less bad than calling.');
  assert.equal(folds(-4), 'Folding is best, so J9s always folds. Calling is less bad than raising.');
  assert.equal(folds(0.1), 'Folding is best, so J9s always folds. Raising and calling are about equally bad.');
  assert.deepEqual([0.31, -0.31, -0.004, 0.004].map(amount), ['+0.31', '−0.31', '0.00', '0.00']);
  // a locked decision (a player model has one everywhere): the lock says how
  // often, so no line may put that down to balance or to what earns more
  const locked = (bet, gains, net) => lastLine({ bet, gains, net }, 'JTo', v, true);
  assert.equal(locked(1, 1, 0.5), `Betting is better by 0.50. ${lockNote(v)}`);
  assert.equal(locked(0.4, 1, 0.01), `Betting and checking earn JTo about the same. ${lockNote(v)}`);
  assert.equal(locked(0.02, 1, -0.5), `Checking is better by 0.50. ${lockNote(v)}`);
  assert.equal(lockNote(v), 'This decision is locked, so the lock sets how often a hand bets.');
}

// ----- one line per combo and per kind of hand -----
{
  const combos = splitCombos(four.hands, four);
  assert.deepEqual(combos.map(c => c.hand.combo), ['4h4d', '6s5s', 'AhKd']);
  near(Math.max(...combos.map(c => c.width)), 2.4 / 2.4);
  const kinds = [G('set'), G('gutshot'), G('ace_high'), G('underpair')];
  const rows = splitRows(four.hands.map(h => ({ ...h, reach: 2 * h.reach })), (h, i) => kinds[i], four);
  const said = rows.map(r => [r.title, r.quiet, r.gains.map(g => `${g.label}: ${g.text}`).join('; '), r.cost?.text]);
  assert.deepEqual(said, [
    ['Sets', false, 'Heads-up with BB +1.20: ahead 90% of the time; Heads-up with SB +0.80: ahead every time', '−1.60 when both fold'],
    ['Gutshots', false, 'Both fold +2.40: a better hand folds every time', '−1.20 heads-up with BB'],
    ['Ace high', true, '', '−0.60 when both fold'],
  ]);
}

// ----- a line that was never solved -----
{
  const v = verbsOf({ label: 'Bet 4 (50%)', kind: 'bet' }, { label: 'Check', kind: 'check' });
  assert.equal(unsolvedNote([], 0, 'BTN', v, false), null);
  assert.equal(unsolvedNote([{ action: 1, share: 0.004 }], 0, 'BTN', v, false),
    'BTN bets only 0.4% of the time here, so there is no bet to explain.');
  const picked = unsolvedNote([{ action: 1, share: 0.004 }], 0, 'BTN', v, true);
  assert.ok(picked.startsWith('BTN makes this bet only 0.4% of the time here, so the solve never learned the play after it.'), picked);
  assert.ok(picked.endsWith('With three players WHY cannot explain this bet yet.'), picked);
  assert.ok(!/lock/i.test(picked), 'no lock is asked for');
  const r = verbsOf({ label: 'Raise 12', kind: 'raise' }, { label: 'Call 4', kind: 'call' });
  const call = unsolvedNote([{ action: 1, share: 0.02 }], 1, 'BB', r, false);
  assert.ok(call.startsWith('BB calls only 2% of the time here') && call.endsWith('cannot explain the raise yet.'), call);
}

// ----- Browse: asked, drawn, refused -----
const words = html => html.replace(/<[^>]*>/g, ' ').replace(/&quot;/g, '"').replace(/\s+/g, ' ');
const clean = html => assert.ok(!/undefined|null|NaN|\[object/.test(html), html);
{
  setSpotPlayers(3);
  const board = cards('Kh9h4c7s');
  const at = ['4h4d', '6s5s', 'AhKd', '9h9d'].map(c => cards(c));
  const strategy = [[0, 1], [0.5, 0.5], [1, 0], [1, 0]];
  const page = Object.assign(Object.create(Browser.prototype), {
    view: {
      node_type: 'action', player: 2, pot: 8, live: [true, true, true],
      actions: [{ label: 'Check', kind: 'check' }, { label: 'Bet 4 (50%)', kind: 'bet' }],
      players: [{ hands: [] }, { hands: [] }, { hands: at.map(([c1, c2], i) => ({ c1, c2, reach: 1, strategy: strategy[i] })) }],
    },
    seats: ['SB', 'BB', 'BTN'], player: 2, path: [{ type: 'action', index: 0 }, { type: 'action', index: 0 }],
    mode: 'why', handsTab: 'why', filterCats: new Set(), actionFilter: null, pendingLockEdits: 0,
    cats: [[classify(board, ...cards('AsAd'), 0.7)], [], at.map(c => classify(board, ...c, 0.5))],
    handIdx: [null, null, new Map(at.map((c, i) => [comboIndex(...c), i]))],
    gridShows: () => true,
    renderActions() {}, renderMatrix() {}, renderLegend() {}, renderHandsPanel() {},
  });
  const calls = [];
  let answer = null;
  globalThis.fetch = async (url, opts) => { calls.push([url, opts.body && JSON.parse(opts.body)]); return answer; };
  const ok = body => ({ ok: true, status: 200, json: async () => body });
  const no = (status, text) => ({ ok: false, status, text: async () => text });

  assert.equal(page.whyBlock(), null);
  answer = ok(reply(FOUR, [SET, BLUFF, CHECK, NONE]));
  await page.loadWhy(page.whyKey());
  assert.equal(calls[0][0], '/api/mw/why');
  assert.deepEqual(calls[0][1].groups, [[storyGroup(page.cats[0][0])], [], page.cats[2].map(storyGroup)], 'every player\'s hands are labelled');
  assert.ok(page.whyReady());
  assert.equal(page.why.verbs.other, 'SB and BB');

  const cell = label => { for (let i = 0; i < 13; i++) for (let j = 0; j < 13; j++) if (cellInfo(i, j).label === label) return [i, j]; };
  const pop = page.whyPopHtml(...cell('44'));
  clean(pop);
  assert.ok(words(pop).includes('Both fold 40% 8.00 12.00 −1.60 No better hand folds.'), words(pop));
  assert.ok(words(pop).includes('Together 12.00 11.50 +0.50 Betting is better, so 44 always bets.'), words(pop));
  assert.ok(pop.includes(`background:${WAY_COLORS.one}`));
  assert.ok(words(page.whyPopHtml(...cell('65s'))).includes('SB and BB cannot gain by answering differently'));
  assert.equal(page.whyPopHtml(...cell('99')), '', 'nothing to say of this hand: its strategy shows');
  const combos = page.whyCombosHtml(...cell('65s'));
  clean(combos);
  assert.ok(words(combos).includes('Heads-up with BB 30% −1.00 3.00 −1.20 Ahead 3% of the time, level 12%.'), words(combos));

  const content = { innerHTML: '', firstElementChild: null, querySelector: () => null };
  page.renderWhyPanel(content);
  clean(content.innerHTML);
  assert.ok(words(content.innerHTML).includes('one stays in'), words(content.innerHTML));
  assert.ok(content.innerHTML.includes('balance sets how often it bets'));

  // BTN is locked here (or plays as a model): nothing puts the bet down to balance
  page.view.locked = true;
  page.renderWhyPanel(content);
  assert.ok(content.innerHTML.includes(lockNote(page.why.verbs)) && !/[Bb]alance/.test(content.innerHTML), content.innerHTML);
  for (const hand of ['44', '65s']) {
    const said = words(page.whyPopHtml(...cell(hand)));
    assert.ok(said.includes(lockNote(page.why.verbs)) && !/[Bb]alance|, so \w+ always/.test(said), said);
  }
  page.view.locked = false;

  // what the server cannot split is said as it says it, and not asked again
  const refuse = async (status, text) => {
    answer = no(status, text);
    page.dropWhy();
    page._whyAsk = null;
    await page.loadWhy(page.whyKey());
    assert.equal(page.whyReady(), false);
    return words(page.whyProgressHtml()).trim();
  };
  const big = 'This spot is too big to work out WHY on the flop. Pick a decision on a later street.';
  assert.equal(await refuse(400, big), big);
  const never = 'Nothing after "Bet 4 (50%)" on the turn is solved: SB takes it only 2.0% of the time.';
  assert.equal(await refuse(400, never), never);
  assert.equal(await refuse(409, 'a solve is running'), 'A solve is running. WHY shows when it stops or finishes. TRY AGAIN');
  // a server from before three players had WHY
  assert.equal(await refuse(404, ''), 'WHY needs the newer GTOpen: restart GTOpen. TRY AGAIN');
}

console.log('ok: WHY view, three players');
