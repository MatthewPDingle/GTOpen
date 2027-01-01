// Another solver's tree read into a spot for SETUP (web/js/tree_text.js).
// node tools/test_tree_text.mjs
import assert from 'node:assert/strict';
import { isTreeText, readTreeText, treeLine } from '../web/js/tree_text.js';

// as such a tree is written: every street and player with the same few keys
const BASE = {
  TreeBuilding: 'V2', Range0: 'AA:0.5,KK,AK,A5s:0.25', Range1: 'QQ,JJ,T9', Board: 'Qs Jh 2h', Pot: '40', EffectiveStacks: '230',
  AllinThreshold: '67', AddAllinOnlyIfLessThanThisTimesThePot: '300', MinimumBetsize: '0', UseUnifiedBetAfterRaise: 'False',
  ForceIPBet: 'False', ForceOOPBet: 'False', CapEnabled: 'False', RemovedLines: '', ExtraLines: '',
  'FlopConfig.BetSize': '30,60', 'FlopConfig.RaiseSize': '40', 'FlopConfig.AddAllin': 'False', 'FlopConfig.DonkBetSize': '',
  'TurnConfig.BetSize': '33.33 66.66', 'TurnConfig.RaiseSize': '50', 'TurnConfig.DonkBetSize': '30',
  'RiverConfig.BetSize': '65', 'RiverConfig.RaiseSize': '40', 'RiverConfig.AddAllin': 'True', 'RiverConfig.DonkBetSize': '65',
  'FlopConfigIP.BetSize': '30,60', 'FlopConfigIP.RaiseSize': '40', 'FlopConfigIP.Dont3bet': 'False',
  'TurnConfigIP.BetSize': '', 'TurnConfigIP.RaiseSize': '', 'RiverConfigIP.BetSize': '65', 'RiverConfigIP.RaiseSize': '40', 'RiverConfigIP.AddAllin': 'True',
  'Rake.Enabled': 'False', 'Rake.Fraction': '0', 'Rake.Cap': '0',
};
const tree = (over = {}, line = (k, v) => `#${k}#${v}`) =>
  Object.entries({ ...BASE, ...over }).filter(([, v]) => v !== null).map(([k, v]) => line(k, v)).join('\r\n');
const read = over => readTreeText(tree(over));
/** One note says this, and only one. */
const says = (notes, ...res) => res.forEach(re => assert.equal(notes.filter(n => re.test(n)).length, 1, `${re} in ${notes.join(' | ')}`));

// told apart from a range, also a part of a tree and one whose first lines are missing
for (const text of [tree(), '#Range0#AA', '\ufeff#Type#NoLimit', 'copied from another tool:\n  #EffectiveStacks#230', '#FlopConfig.BetSize#33', 'add_info_line "#Pot#40"']) assert.equal(isTreeText(text), true, text);
for (const text of ['AA,KK:0.5', '[50]AA[/50]', 'KcQc: 0.56, AsKs: 1', '22+,A2s+\nKTo+', '# a comment\nAA', 'AA#KK', 'AA #x#KK', '##', '', null]) assert.equal(isTreeText(text), false, String(text));

const { spot, notes, missing } = read();
assert.equal(missing, '');
assert.equal(spot.board, 'QsJh2h');
assert.equal(spot.range_oop, 'AA:0.5,KK,AK,A5s:0.25');
assert.equal(spot.range_ip, 'QQ,JJ,T9');
assert.deepEqual([spot.starting_pot, spot.effective_stack, spot.allin_threshold, spot.add_allin], [40, 230, 67, false]);
assert.deepEqual([spot.rake_pct, spot.rake_cap], [0, 0]);
// an all-in is added where the other solver adds it, up to its share of the pot; no donk bet on the first street
assert.deepEqual(spot.oop, [
  { bet: '30 60', raise: '40', donk: '' },
  { bet: '33.33 66.66', raise: '50', donk: '30' },
  { bet: '65 a300', raise: '40 a300', donk: '65 a300' }]);
assert.deepEqual(spot.ip, [
  { bet: '30 60', raise: '40', donk: '' },
  { bet: '', raise: '', donk: '' },
  { bet: '65 a300', raise: '40 a300', donk: '' }]);
// the one thing this tree does otherwise is said
assert.equal(notes.length, 1);
assert.match(notes[0], /^All-in threshold 67%: the other solver counts it from the whole stack/);
assert.equal(treeLine(spot), 'Qs Jh 2h · pot 40 · stack 230');

// a script has the same lines in commands of its own, or bare ones before its commands
assert.deepEqual(readTreeText(`reset_tree_info\n${tree({}, (k, v) => `add_info_line "#${k}#${v}"`)}\nclear_lines\nadd_line 0 0 0 26`), { spot, notes, missing });
assert.deepEqual(readTreeText(`${tree()}\nset_board QsJh2h\nadd_line 0 0 0 26`), { spot, notes, missing });

// a limit the stacks never reach is a plain all-in; so is none at all
const riverBet = over => read(over).spot.oop[2].bet;
assert.equal(riverBet({ AddAllinOnlyIfLessThanThisTimesThePot: '1000000' }), '65 a');
assert.equal(riverBet({ AddAllinOnlyIfLessThanThisTimesThePot: null }), '65 a');
assert.equal(riverBet({ EffectiveStacks: '120' }), '65 a', 'exactly the limit is within it');
assert.equal(riverBet({ EffectiveStacks: '120.5' }), '65 a300');
// The other solver adds one to the sizes there are: a row without any stays empty, one with only a size left out here does not. None twice
const thin = read({ 'RiverConfig.BetSize': '', 'RiverConfigIP.RaiseSize': null, 'RiverConfig.RaiseSize': '20c', 'RiverConfig.DonkBetSize': '20c' }).spot;
assert.deepEqual([thin.oop[2], thin.ip[2]], [{ bet: '', raise: 'a300', donk: 'a300' }, { bet: '65 a300', raise: '', donk: '' }]);
assert.equal(riverBet({ 'RiverConfig.BetSize': '50 allin', AddAllinOnlyIfLessThanThisTimesThePot: '0' }), '50 a');
// no donk size means no donk bet, an all-in one neither
assert.equal(read({ 'RiverConfig.DonkBetSize': '' }).spot.oop[2].donk, '');

// a turn or river tree: earlier streets are never played, and the threshold is the same on the last street
const river = read({ Board: 'QsJh2h 5c5d', 'FlopConfig.BetSize': '3e', AllinThreshold: '67' });
assert.equal(river.spot.board, 'QsJh2h5c5d');
assert.deepEqual(river.spot.oop[0], { bet: '', raise: '', donk: '' });
assert.equal(river.spot.oop[2].donk, '', 'nobody bet before the first street');
assert.deepEqual(river.notes, []);
assert.deepEqual(read({ AllinThreshold: '100' }).notes, []);
assert.equal(read({ AllinThreshold: null }).spot.allin_threshold, 100);

// rake as a share, only when it is on
const raked = read({ 'Rake.Enabled': 'True', 'Rake.Fraction': '0.05', 'Rake.Cap': '12' }).spot;
assert.deepEqual([raked.rake_pct, raked.rake_cap], [5, 12]);
assert.equal(treeLine(raked), 'Qs Jh 2h · pot 40 · stack 230 · 5% rake');
assert.equal(read({ 'Rake.Fraction': '0.05' }).spot.rake_pct, 0);
const rake = cut => read({ 'Rake.Enabled': 'True', 'Rake.Fraction': cut }).spot.rake_pct;
assert.deepEqual([rake('0.07'), rake('0.001'), rake('1'), rake('5')], [7, 0.1, 1, 5], 'nobody takes the whole pot');

// a multiple is kept, and that its re-raises are not the same is said once; streets before the board's do not count
const times = read({ AllinThreshold: '100', 'FlopConfig.RaiseSize': '3x', 'TurnConfigIP.RaiseSize': '40, 2.50x' });
assert.deepEqual([times.spot.oop[0].raise, times.spot.ip[1].raise], ['3x', '40 2.5x']);
assert.equal(times.notes.length, 1);
assert.match(times.notes[0], /^Raises like 2\.5x: the other solver counts a re-raise from what is left to call, .* larger here\.$/);
assert.deepEqual(read({ Board: 'QsJh2h5c5d', 'FlopConfig.RaiseSize': '3x' }).notes, []);

// a size GTOpen does not have is named once with every place, and so is where that leaves none
const chips = read({ AllinThreshold: '100', 'FlopConfig.BetSize': '30c', 'FlopConfigIP.BetSize': '33, 30c', 'TurnConfig.RaiseSize': '20c 50c', 'TurnConfig.DonkBetSize': '20c', 'RiverConfigIP.BetSize': '3x' });
assert.deepEqual([chips.spot.oop[0].bet, chips.spot.ip[0].bet, chips.spot.oop[1].raise, chips.spot.oop[1].donk, chips.spot.ip[2].bet], ['', '33', '', '', 'a300']);
assert.deepEqual(chips.notes, [
  'Sizes GTOpen does not have were left out: “30c” (flop OOP bet, flop IP bet), “20c” (turn OOP raise, turn OOP donk), “50c” (turn OOP raise), “3x” (river IP bet).']);
assert.equal(chips.missing, 'No size is left for: flop OOP bet, turn OOP raise, turn OOP donk. Type one under Bet sizing, or that play is not in the tree.');

// the geometric size has the same letter in both; four streets are none, nor is a limit of nothing
const geometric = read({ AllinThreshold: '100', 'FlopConfig.BetSize': '3e', 'FlopConfigIP.BetSize': '33, 3E200', 'TurnConfig.RaiseSize': '2e87.5 4e', 'TurnConfig.DonkBetSize': 'e', 'RiverConfigIP.BetSize': 'e0 75' });
assert.deepEqual([geometric.spot.oop[0].bet, geometric.spot.ip[0].bet, geometric.spot.oop[1].raise, geometric.spot.oop[1].donk], ['3e', '33 3e200', '2e87.5', 'e']);
assert.deepEqual(geometric.notes, ['Sizes GTOpen does not have were left out: “4e” (turn OOP raise), “e0” (river IP bet).']);
assert.equal(geometric.missing, '');

// a bet of nothing is no size, nor a raise to the bet itself
const nothing = read({ AllinThreshold: '100', 'FlopConfig.BetSize': '0 33', 'TurnConfig.RaiseSize': '1x 50' });
assert.deepEqual([nothing.spot.oop[0].bet, nothing.spot.oop[1].raise], ['33', '50']);
says(nothing.notes, /left out: “0” \(flop OOP bet\), “1x” \(turn OOP raise\)\.$/);

// what is left out or different is said, once each
const said = read({ AllinThreshold: '100', Board: 'Qs Qs 2h', 'FlopConfig.BetSize': '30 20c', 'FlopConfigIP.Dont3bet': 'True',
  ForceOOPBet: 'True', CapEnabled: 'True', RemovedLines: '0 12', ExtraLines: '0 99', MinimumBetsize: '5', 'ICM.Enabled': 'True' });
assert.equal(said.spot.board, undefined);
assert.equal(said.spot.oop[0].bet, '30');
says(said.notes, /board “Qs Qs 2h” could not be read/, /“20c” \(flop OOP bet\)/, /not to 3-bet on the flop \(IP\)\./, /first player is made to bet/,
  /cap on raises/, /taken out of the tree/, /added to the tree/, /smallest bet there \(5 chips\)/, /tournament payouts/);
assert.equal(said.notes.length, 9);
for (const Board of ['Qs Jh', 'Qs Jh 2h 5c 5d 9s', 'Qs Jh 2x', '']) assert.equal(read({ Board }).spot.board, undefined, Board);

// Newer trees have other names for the lines changed by hand, and two more rules
const third = read({ AllinThreshold: '100', RemovedLines: null, ExtraLines: null, UseUnifiedBetAfterRaise: null, UseUnifiedRaiseAfterRaise: 'True',
  MergeSimilarBets: 'True', RemovedLines_2: 'Check, Bet 33, Call, Check, Bet 33\\\\0Bet 75, Call, Bet 33', ExtraLines_2: 'Check, Check, Bet 300, Raise 2.2x' }).notes;
says(third, /^One raise size after a raise/, /^Sizes close to each other are merged there/, /taken out of the tree by hand/, /added to the tree by hand/);
assert.equal(third.length, 4);

// a setting nobody here has seen is named, unless it is off; so is another game
const news = read({ AllinThreshold: '100', Type: 'Limit', 'FlopConfig.NewRule': 'True', AnotherRule: '3', 'RiverConfigIP.NewRule': '50', 'TurnConfigIP.NewRule': 'False', ThirdRule: '0', 'ICM.Payouts': '50 30' });
assert.deepEqual(news.notes, ['The game there is “Limit”. Here it is no limit.', 'Settings GTOpen does not know were passed over: FlopConfig.NewRule, AnotherRule, RiverConfigIP.NewRule.']);
assert.deepEqual(read({ AllinThreshold: '100', Type: 'NoLimit', CapMode: 'NoLimit', Cap: '0', UnifiedBetAfterRaise: '50' }).notes, []);

// it rounds bets to whole chips: said where that is a part of the pot worth naming
says(read({ Pot: '12', EffectiveStacks: '60' }).notes, /^The other solver rounds every bet to whole chips/);
assert.equal(read({ Pot: '25', AllinThreshold: '100' }).notes.length, 0);

// the same rule on several streets is one note
assert.match(read({ AllinThreshold: '100', 'FlopConfigIP.Dont3bet': 'True', 'RiverConfigIP.Dont3bet': 'True', 'TurnConfig.Dont3bet': 'True' }).notes.join('|'),
  /^The tree says not to 3-bet on the turn \(OOP\), flop \(IP\), river \(IP\)\. GTOpen has no such rule, so the re-raise is in the tree\.$/);

// a number that is there but cannot be read is never passed over: without the pot or the stacks there is no spot, without another one the note says what counts
const odd = read({ AllinThreshold: '67,5', AddAllinOnlyIfLessThanThisTimesThePot: '3,5', 'Rake.Enabled': 'True', 'Rake.Fraction': '0,05', MinimumBetsize: '0,5' });
assert.deepEqual([odd.spot.allin_threshold, odd.spot.rake_pct, odd.spot.oop[2].bet], [100, 0, '65 a']);
says(odd.notes, /all-in threshold there, “67,5”, could not be read\. It is 100% here\.$/, /limit for an all-in there, “3,5”, could not/, /rake there, “0,05”, could not be read\. There is none here\.$/, /smallest bet there \(0,5 chips\)/);
says(read({ 'Rake.Enabled': 'True', 'Rake.Fraction': '0.05', 'Rake.Cap': '1.2.3' }).notes, /rake cap there, “1\.2\.3”, could not be read\. The rake has none here\.$/);

// a long gap in a line takes no time, and what cannot be read is quoted short
const gap = `#Board#Qs${' '.repeat(3e5)}x`, began = performance.now();
assert.equal(isTreeText(gap), true);
assert.match(readTreeText(`${tree({ Board: null })}\n${gap}`).notes[0], /^The board “Qs {38}…” could not be read/);
assert.equal(isTreeText(`AA,KK${' '.repeat(3e5)}#`), false);
assert.ok(performance.now() - began < 2000, `${performance.now() - began} ms`);
assert.throws(() => readTreeText(tree({ Pot: '4'.repeat(500) })), e => e.message.length < 100);

// not a tree, or not one for this page
const bad = (text, re) => assert.throws(() => readTreeText(text), re);
bad('AA,KK', /not a tree GTOpen can read/);
bad(tree({ Pot: '' }), /no pot \(#Pot#\)/);
bad(tree({ EffectiveStacks: null }), /no stacks \(#EffectiveStacks#\)/);
bad(tree({ Pot: '40,5' }), /pot could not be read: #Pot#40,5$/);
bad(tree({ EffectiveStacks: '0' }), /stacks could not be read: #EffectiveStacks#0$/);
bad(tree({ Range1: '' }), /player in position/);
bad(tree({ Range0: null }), /out of position/);
bad(tree({ Type: 'Preflop' }), /preflop tree/);

console.log('tree text: ok');
