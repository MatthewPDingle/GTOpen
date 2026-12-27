// The side game of a flop sent from a Preflop Lab game that has one, on the
// Setup/Solve Postflop page: what each player gains when a player wins the
// pot (the spot's `side_gains`, winner by player in the order they act). The
// row shows only for such a spot; its box solves the flop without the side
// game. The numbers themselves come from the Lab, where the round is set up.

import { sideWorthText } from './preflop_side_game.js';

/** A spot's side game as one canonical string, or null: the server's echo
 *  must compare equal to the page's own request (as `icmFingerprint`). */
export const sideFingerprint = gains => (Array.isArray(gains)
  ? JSON.stringify(gains.map(row => row.map(x => Math.round(+x * 1e6) / 1e6))) : null);

/**
 * Builds the row after `anchor`. `names` gives the players in the order they
 * act, `payouts` whether tournament payouts are on (a spot has one or the
 * other), `onChange` runs when the box is clicked.
 */
export function createPostflopSideGame(anchor, { names, payouts = () => false, onChange = () => {} }) {
  let gains = null;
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

  // three players' gains stay with a three-player spot
  const fits = () => !!gains && gains.length === names().length && !payouts();
  function render() {
    row.hidden = !fits();
    if (!row.hidden) text.textContent = sideWorthText(gains, names());
    text.hidden = !on.checked;
  }
  on.addEventListener('change', () => { render(); onChange(); });
  render();
  return {
    /** The request's `side_gains`, or undefined. */
    request: () => (fits() && on.checked ? gains : undefined),
    /** Fill from an export's or a request's `side_gains` (falsy: none). */
    set(value) {
      gains = Array.isArray(value) ? value : null;
      on.checked = !!gains;
      render();
    },
    /** Again after the players, their names or the payouts changed. */
    refresh: render,
  };
}
