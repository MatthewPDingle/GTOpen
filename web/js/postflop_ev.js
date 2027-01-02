import { payoutsText } from './postflop_icm.js';
import { sideLabel } from './postflop_side_game.js';

// The open solve or saved report owns these units, even if Setup has changed.
// Keep the winner-take-all exception in step with TreeConfig::chip_ev.
// (`adds`: what makes a pot worth more or less than its chips)
const ICM = { label: 'ICM EV', units: 'ICM bb equivalents', what: 'ICM EV in big blind equivalents.', adds: 'the prizes' };
const SIDE = { label: 'Side game EV', units: 'bb including the side game', what: 'EV in bb including the side game.', adds: 'the side game' };

/** Null for chip EV, where a share of the chip pot and EQR have meaning. */
export function evMode(spot) {
  if (spot?.side_gains || spot?.seven_deuce) return SIDE;
  const icm = spot?.icm;
  if (!icm) return null;
  const b = icm.bounties;
  const bounty = b?.paid > 0 && b.seats?.some(x => x > 0);
  return icm.payouts?.length && icm.payouts.slice(1).every(x => x === 0) && !bounty ? null : ICM;
}

export function evTip(mode, players = 2) {
  if (!mode) return '';
  return mode.what + ' Fold is 0.00. Positive EV beats folding. ' +
    (players > 2
      ? 'When you can fold, each hand counts what the others do after you fold. Otherwise EV is measured from giving the pot to each live opponent in turn, with equal weight.'
      : 'Even when you cannot fold, EV is measured from giving up the pot now.');
}

/** What a spot pays beside its pot, for the lines that name its pot and
 *  stacks: "tournament payouts", "side game", "7-2 prize 25" ('' for a plain
 *  cash game). */
export const extraLabel = spot => payoutsText(spot?.icm) || sideLabel(spot);

/** Rake and all that in a report's heading: "rake 5% · 7-2 prize 25". A
 *  tournament takes no rake. */
export function moneyText(spot) {
  const rake = spot.icm && !(+spot.rake_pct > 0) ? '' : `rake ${spot.rake_pct}%`;
  return [rake, extraLabel(spot)].filter(Boolean).join(' · ');
}

export const NO_EQR = 'EQR is unavailable because winning the pot can be worth a different amount from the chips in it.';
