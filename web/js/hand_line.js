// The line under the Preflop Lab's chart. The exact numbers of a hand are in
// the tip over it, which a mouse opens and a finger too where a tap has nothing
// else to do (tooltip.js). Where a tap picks the hand for a lock it opens no
// tip, so the line gives the numbers of the hand a finger picked last.
// node tools/test_tap_tips.mjs

export function createHandLine(grid) {
  let line = null, at = null, hint = '', tapped = null, finger = false;
  const write = () => {
    line.classList.toggle('numbers', !!tapped);
    // the words of the tip: a line for the hand and one for each action
    if (tapped) line.textContent = tapped.dataset.tip.replaceAll('  ', '\u00a0').replaceAll('\n', ' \u00b7 ');
    else line.innerHTML = hint;
  };
  grid.addEventListener('pointerdown', e => { finger = e.pointerType === 'touch'; });
  grid.addEventListener('click', e => {
    const cell = e.target.closest('.cell');
    if (!line || !finger || cell?.getAttribute('role') !== 'button') return;
    tapped = cell;
    write();
  });
  return {
    /** The chart of a decision is drawn, anew or for the first time. `words`,
     *  as markup, stand in the line until a hand of this decision is picked. */
    show(el, decision, words) {
      if (decision !== at) tapped = null;
      [line, at, hint] = [el, decision, words];
      write();
    },
    /** There is no chart. */
    clear() { line = at = tapped = null; },
  };
}
