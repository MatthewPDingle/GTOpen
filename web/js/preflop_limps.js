// Who may limp in the Preflop Lab: call the big blind, or a straddle, with no
// raise in. A seat that may not raises or folds there.
//
// A scenario keeps the form's answer (preflop_seat_list.js) as
//   limp        whether anybody may: all there was before the seats
//   limpSeats   '' (everyone) | 'sb' | 'pick'
//   noLimp      with 'pick', the names of the seats that may not
// The engine takes `limp` and, where only some seats may, the others as
// `no_limp_seats`. A game where everyone may, or nobody, has no such key.

import { blindPosts, noBlinds } from './preflop_blinds.js';
import { answerFor, barredSeats, createSeatList } from './preflop_seat_list.js';

const USUAL = { none: () => false, sb: p => p === 'SB' };

const answerOf = s => ({ choice: s.limp ? s.limpSeats : 'none', off: s.noLimp });
const fieldsOf = ({ choice, off }) => ({ limp: choice !== 'none', limpSeats: choice === 'none' ? '' : choice, noLimp: off });

/** The seats that owe something with no raise in: not the last to act, nor a
 *  small blind as big as the big one. */
const limpers = (positions, posts) => positions.filter((_, i) => posts[i] < Math.max(...posts));

/** Engine fields. Every seat barred one by one is a game without limps, and so
 *  is one without blinds: there is nothing to call, a seat checks. */
export function limpConfig(positions, scenario) {
  if (noBlinds(scenario)) return { limp: false };
  const seats = limpers(positions, blindPosts(positions, scenario));
  const off = barredSeats(USUAL, seats, answerOf(scenario));
  if (!scenario.limp || (off.length && off.length === seats.length)) return { limp: false };
  return { limp: true, ...(off.length ? { no_limp_seats: off.map(p => positions.indexOf(p)) } : {}) };
}

/** Whether a game needs a GTOpen program that knows limps by seat. */
export const usesLimpSeats = cfg => !!cfg?.no_limp_seats?.length;

/** The scenario fields for a loaded game. */
export function limpsFromConfig(cfg) {
  if (!cfg.limp) return fieldsOf({ choice: 'none', off: [] });
  const seats = limpers(cfg.positions, cfg.posts);
  return fieldsOf(answerFor(USUAL, seats, seats.filter(p => cfg.no_limp_seats?.includes(cfg.positions.indexOf(p)))));
}

/** The form's line. `table()` gives the form's {positions, scenario} with the
 *  blinds and the straddle: they decide who can limp. */
export function createLimps(els, table, changed) {
  let known = []; // while a blind is being typed there is no table to read
  const list = createSeatList(els, {
    usual: USUAL,
    table: () => table().positions,
    seats: () => {
      const { positions, scenario } = table();
      try { known = limpers(positions, blindPosts(positions, scenario)); } catch { /* keep the last ones */ }
      return known;
    },
    name: 'Seats that may limp',
    tip: (p, may) => (may ? `${p} may limp. Click for raise or fold only.` : `${p} raises or folds when nobody has raised. Click to let ${p} limp.`),
    why: p => `${p} has nothing to call when nobody has raised, so it checks instead of limping.`,
  }, changed);
  return {
    /** The scenario fields the form holds now. */
    scenario: () => fieldsOf(list.answer()),
    restore: scenario => list.show(answerOf(scenario)),
    load: cfg => list.show(answerOf(limpsFromConfig(cfg))),
    render: list.render,
  };
}
