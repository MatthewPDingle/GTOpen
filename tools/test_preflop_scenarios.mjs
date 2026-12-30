// When two scenarios of the Preflop Lab build the same game, however their boxes are filled in (web/js/preflop_scenarios.js).
// node tools/test_preflop_scenarios.mjs
import assert from 'node:assert/strict';
import { scenarioConfig, scenarioGame } from '../web/js/preflop_scenarios.js';
import { icmFromConfig, icmScenario } from '../web/js/preflop_icm.js';
import { bountiesFromConfig } from '../web/js/preflop_bounties.js';

const table = {
  smallBlind: 0.5, bigBlind: 1, players: 6, stack: 100, opens: '2.5', mult: '3', maxRaises: 3, jamPct: 30,
  limp: true, allin: false, ante: 0, rakePct: 5, rakeCap: 3,
};
const game = more => { const text = scenarioGame({ ...table, ...more }); assert.ok(text); return text; };
const same = (a, b) => assert.equal(game(a), game(b));
const differ = (a, b) => assert.notEqual(game(a), game(b));

// ----- sizes: an opened game writes out what an empty box meant -----
same({ opens: '2.5, 4' }, { opens: '2.50,4' });
differ({ opens: '2.5' }, { opens: '2.5,4' });
same({}, { laterMult: '3', limperExtra: '', callerMoney: false, multOop: '', laterOop: '' });
same({ multOop: '4' }, { multOop: '4', laterMult: '3', laterOop: '4' });
same({ multOop: '4', laterMult: '2.3' }, { multOop: '4', laterMult: '2.3', laterOop: '' });
differ({ multOop: '4', laterMult: '2.3' }, { multOop: '4', laterMult: '2.3', laterOop: '4' });
const empty = { open: '', three: '', later: '' };
same({}, { positionSizes: { UTG: empty, HJ: empty, CO: empty, BTN: empty, SB: empty, BB: empty } });
same({ positionSizes: { BTN: { open: '2, 3' } } }, { positionSizes: { UTG: empty, BTN: { ...empty, open: '2,3' } } });
differ({ positionSizes: { BTN: { open: '2' } } }, { positionSizes: { CO: { open: '2' } } });
// nobody limps: what a raise over a limper adds does not matter
same({ limp: false, limperExtra: '1' }, { limp: false });
differ({ limperExtra: '1' }, {});

// ----- stacks: one seat has its own, and an opened game says all six -----
const all = (rest, own) => ({ UTG: rest, HJ: rest, CO: rest, BTN: rest, SB: rest, BB: rest, ...own });
same({ seatStacks: { BTN: '40' } }, { seatStacks: all('100', { BTN: '40' }) });
same({ stack: 40, seatStacks: { BTN: '100' } }, { stack: 100, seatStacks: all('40', { BTN: '100' }) });
same({ seatStacks: { BTN: '100', CO: '' } }, {});
same({ seatStacks: { UTG1: '40' } }, {}); // no such seat at six
differ({ seatStacks: { BTN: '40' } }, {});

// ----- blinds, antes, splash pot, straddles -----
same({ smallBlind: 2, bigBlind: 5 }, { smallBlind: 0.4, bigBlind: 1 });
same({ smallBlind: 1, bigBlind: 3 }, { smallBlind: 0.333333, bigBlind: 1 });
differ({}, { smallBlind: 0.4 });
same({ ante: 0.125 }, { ante: 0.125, anteBy: 'each' });
differ({ ante: 1 }, { ante: 1, anteBy: 'bb' });
differ({ ante: 1, anteBy: 'bb' }, { ante: 0.5, anteBy: 'bb' });
same({}, { ante: 0, anteBy: 'bb' }); // nobody pays none
same({}, { splash: 0 });
differ({ splash: 5 }, { splash: 10 });
same({ straddle: 2 }, { straddle: 2, straddleType: '', straddleSeat: '', straddleFirst: '', straddleAmounts: '' });
differ({ straddle: 2 }, { straddle: 2, straddleType: 'btn' });

// ----- the jam rule and the rake: a scenario from before there was a choice has none -----
const { jamPct: _, ...before } = table;
assert.equal(scenarioGame(before), game({ jamPct: 85 }));
same({ jamPct: 30 }, { jamPct: '30' });
differ({ jamPct: '' }, {});
same({}, { rakeType: 'noflop' });
differ({}, { rakeType: 'full' });
same({ rakePct: 0, rakeType: 'full' }, { rakePct: 0, rakeCap: 0 }); // no rake, no rule

// ----- limps: a scenario from before the list says yes or no -----
const { limp } = table, notLimp = { limp: true, limpSeats: 'pick', noLimp: ['UTG', 'HJ', 'CO', 'BTN'] };
same({ limp }, { limp, limpSeats: '', noLimp: [] });
differ({ limp: true }, { limp: false });
same({ limp: true, limpSeats: 'sb' }, notLimp);
differ({ limp: true, limpSeats: 'sb' }, { limp: true });
differ({ limp: true, limpSeats: 'sb' }, { limp: false });
same({ limp: true, limpSeats: 'pick', noLimp: ['UTG', 'HJ', 'CO', 'BTN', 'SB'] }, { limp: false });
same({ limp: true, limpSeats: 'pick', noLimp: ['BB'] }, { limp: true }); // it checks

// ----- cold calls: the seats that may not, however they were picked -----
const notCold = { coldCalls: 'pick', noColdCall: ['HJ', 'CO', 'BTN', 'SB'] };
same({}, { coldCalls: '', noColdCall: [] });
same({}, { coldCalls: 'pick', noColdCall: ['UTG'] }); // the first to act faces no raise
same({ coldCalls: 'bb' }, notCold);
differ({ coldCalls: 'bb' }, {});
differ({ coldCalls: 'bb' }, { coldCalls: 'none' });

// ----- side games -----
const standUp = { kind: 'stand_up', amount: 2, seated: ['HJ', 'BB'] }, sevenDeuce = { kind: 'seven_deuce', amount: '5' };
same({}, { sideGame: null });
differ({}, { sideGame: standUp });
same({ sideGame: standUp }, { sideGame: { ...standUp, seated: ['BB', 'HJ'] } });
same({ sideGame: sevenDeuce }, { sideGame: { ...sevenDeuce, amount: 5, suited: true, everyone: true } });
differ({ sideGame: sevenDeuce }, { sideGame: { ...sevenDeuce, suited: false } });

// ----- tournaments: as the engine keeps them, and back on the form -----
const icm = { on: true, payouts: '50, 30, 20', fieldCount: '12', fieldStack: '', stage: 'ft', stackOff: '', edited: true };
const opened = s => {
  const config = { ...scenarioConfig(s), realization: 'leafnet' };
  config.icm = { stack_off: 0.4, stack_off_3p: 0.2, ...config.icm };
  return { ...s, ...icmScenario(icmFromConfig(config), '0', '0'), seatBounties: bountiesFromConfig(config).rows };
};
const tournament = { ...table, icm };
assert.equal(scenarioGame(opened(tournament)), scenarioGame(tournament));
same({}, { icm: { ...icm, on: false } });
differ({}, { icm });
differ({ rakePct: 0, rakeCap: 0 }, { icm });
differ({ icm }, { icm: { ...icm, payouts: '60, 40' } });
differ({ icm }, { icm: { ...icm, fieldCount: '13' } });
same({ icm }, { icm, splash: 5, sideGame: standUp }); // no such thing in a tournament
const knockout = { ...tournament, icm: { ...icm, bounty: 'pko', startBounty: '0.1', avgBounty: '2.83' }, seatBounties: { BTN: '7.5', CO: '2.83' } };
assert.equal(scenarioGame(opened(knockout)), scenarioGame(knockout));
assert.notEqual(scenarioGame({ ...knockout, seatBounties: {} }), scenarioGame(knockout));

// ----- a box that cannot be read is no game -----
assert.equal(scenarioGame({ ...table, laterMult: 'three' }), null);
assert.equal(scenarioGame({ ...table, seatStacks: { BTN: '-5' } }), null);
console.log('preflop scenarios: ok');
