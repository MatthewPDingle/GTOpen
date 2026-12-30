// Who may cold call in the Preflop Lab: call a raise before having acted (a
// blind that calls a raise counts). A seat that may not raises or folds there.
//
// A scenario keeps the form's answer (preflop_seat_list.js) as
//   coldCalls   '' (everyone, like a scenario from before the setting existed)
//               | 'bb' | 'none' | 'pick'
//   noColdCall  with 'pick', the names of the seats that may not
// The engine takes the seats that may not as `no_cold_call_seats`, and leaves
// them the call where they have nothing else: against an all-in, or a raise
// nobody can raise again. A game where everyone may has no such key.

import { answerFor, barredSeats, createSeatList } from './preflop_seat_list.js';
import { preflopOrder, straddleConfig } from './preflop_straddle.js';

const USUAL = { none: () => false, bb: p => p === 'BB' };

const answerOf = scenario => ({ choice: scenario.coldCalls, off: scenario.noColdCall });
const fieldsOf = ({ choice, off }) => ({ coldCalls: choice, noColdCall: off });

/** The seats that can meet a raise before they act: all but the first to act. */
function coldSeats(config) {
  const first = preflopOrder(config)[0];
  return config.positions.filter((_, i) => i !== first);
}
const seatsOf = (positions, scenario) => coldSeats({ positions, ...straddleConfig(positions, scenario) });

/** Engine fields: nothing at all when everyone may cold call. */
export function coldCallConfig(positions, scenario) {
  const off = barredSeats(USUAL, seatsOf(positions, scenario), answerOf(scenario));
  return off.length ? { no_cold_call_seats: off.map(p => positions.indexOf(p)) } : {};
}

/** Whether a game needs a GTOpen program that knows the setting. */
export const usesColdCalls = cfg => !!cfg?.no_cold_call_seats?.length;

/** The scenario fields for a loaded game. */
export function coldCallsFromConfig(cfg) {
  const seats = coldSeats(cfg);
  return fieldsOf(answerFor(USUAL, seats, seats.filter(p => cfg.no_cold_call_seats?.includes(cfg.positions.indexOf(p)))));
}

/** The form's line. `table()` gives the form's {positions, scenario}: a
 *  straddle changes who acts first. */
export function createColdCalls(els, table, changed) {
  const list = createSeatList(els, {
    usual: USUAL,
    table: () => table().positions,
    seats: () => { const { positions, scenario } = table(); return seatsOf(positions, scenario); },
    name: 'Seats that may cold call',
    tip: (p, may) => (may ? `${p} may cold call. Click for raise or fold only.` : `${p} raises or folds against a raise. Click to let ${p} cold call.`),
    why: p => `${p} acts first, so nobody can have raised before it.`,
  }, changed);
  return {
    /** The scenario fields the form holds now. */
    scenario: () => fieldsOf(list.answer()),
    restore: scenario => list.show(answerOf(scenario)),
    load: cfg => list.show(answerOf(coldCallsFromConfig(cfg))),
    render: list.render,
  };
}
