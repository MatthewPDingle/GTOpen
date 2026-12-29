// The side game of a flop sent from a Preflop Lab game that has one, on the
// Setup/Solve Postflop page. A spot has one of two:
//   side_gains   what each player gains when a player wins the pot (winner by
//                player, in the order they act): stand-up, squid, a prize for
//                one seat;
//   seven_deuce  { gain, pay, suited }: what winning the pot with 7-2 brings,
//                and what the other player pays of it (two players only).
// The row shows only for such a spot; its box solves the flop without the side
// game. The numbers come from the Lab, where the round is set up. A flop for
// three players leaves seven-deuce out: the row then has only the export's
// note saying so (`side_note`).

import { sideWorthText } from './preflop_side_game.js';

const round = x => Math.round(+x * 1e6) / 1e6;
const bb = x => String(+(+x).toFixed(2));

/** A spot's side game as one canonical string, or null: the server's echo
 *  must compare equal to the page's own request (as `icmFingerprint`). */
export const sideFingerprint = spot => {
  if (Array.isArray(spot?.side_gains)) return JSON.stringify(spot.side_gains.map(row => row.map(round)));
  const prize = spot?.seven_deuce;
  return prize ? JSON.stringify(['7-2', round(prize.gain), round(prize.pay), prize.suited !== false]) : null;
};

/** The seven-deuce prize as one sentence for the form. */
export function sevenDeuceText(prize) {
  const from = +prize.pay >= +prize.gain ? ', paid by the other player'
    : +prize.pay > 0 ? `, ${bb(prize.pay)} bb of it from the other player` : '';
  return `Winning the pot with ${prize.suited === false ? 'offsuit ' : ''}7-2 pays ${bb(prize.gain)} bb extra${from}.`;
}

/** The seven-deuce prize among a spot's pot, stack and rake: "7-2 prize 25",
 *  or '' without one. */
export const prizeLabel = spot => (spot?.seven_deuce ? `7-2 prize ${bb(spot.seven_deuce.gain)}` : '');
/** The same for either kind of side game. */
export const sideLabel = spot => (Array.isArray(spot?.side_gains) ? 'side game' : prizeLabel(spot));

/**
 * Builds the row after `anchor`. `names` gives the players in the order they
 * act, `payouts` whether tournament payouts are on (a spot has one or the
 * other), `onChange` runs when the box is clicked.
 */
export function createPostflopSideGame(anchor, { names, payouts = () => false, onChange = () => {} }) {
  let gains = null, prize = null, note = '';
  const row = document.createElement('div');
  row.className = 'postflop-side';
  const label = document.createElement('label');
  label.className = 'check';
  label.dataset.tip = 'This flop came from a Preflop Lab game with a side game, so winning the pot is worth more '
    + 'than the pot. The bb values of the solve include it. Clear the box to solve the flop without it.';
  const on = document.createElement('input');
  on.type = 'checkbox';
  label.append(on, ' side game');
  const text = document.createElement('p');
  row.append(label, text);
  anchor.after(row);

  // three players' gains stay with a three-player spot, a prize for 7-2 with a two-player one
  const fits = () => !payouts() && (gains ? gains.length === names().length : !!prize && names().length === 2);
  function render() {
    const priced = fits();
    row.hidden = !priced && !note;
    label.hidden = !priced;
    if (!row.hidden) text.textContent = !priced ? note : gains ? sideWorthText(gains, names()) : sevenDeuceText(prize);
    text.hidden = priced && !on.checked;
  }
  on.addEventListener('change', () => { render(); onChange(); });
  render();
  return {
    /** The request's `side_gains` or `seven_deuce`, or no key at all. */
    request: () => (!fits() || !on.checked ? {} : gains ? { side_gains: gains } : { seven_deuce: prize }),
    /** Fill from an export or a spot request. */
    set(spot) {
      gains = Array.isArray(spot?.side_gains) ? spot.side_gains : null;
      prize = (!gains && spot?.seven_deuce) || null;
      note = spot?.side_note || '';
      on.checked = !!(gains || prize);
      render();
    },
    /** Again after the players, their names or the payouts changed. */
    refresh: render,
  };
}
