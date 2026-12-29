// The line under the Preflop Lab's chart. The exact numbers of a hand are in
// the tip over it, which a mouse opens and a finger too where a tap has nothing
// else to do (tooltip.js). Where a tap picks the hand for a lock it opens no
// tip, so the line gives the numbers of the hand a finger picked last.
// node tools/test_tap_tips.mjs

export function createHandLine(grid) {
  let line = null, at = null, hint = '', tapped = null, finger = false;
  const write = () => {
    const tip = tapped?.dataset.tip;
    line.classList.toggle('numbers', !!tip);
    // the words of the tip: a line for the hand and one for each action
    if (tip) line.textContent = tip.replaceAll('  ', '\u00a0').replaceAll('\n', ' \u00b7 ');
    else line.innerHTML = hint;
  };
  // the numbers of the hand change under it: Strategy or EV above the chart, and
  // the EVs come a moment later
  const watch = new MutationObserver(() => { if (line && tapped) write(); });
  const pick = cell => {
    tapped = cell;
    watch.disconnect();
    if (cell) watch.observe(cell, { attributes: true, attributeFilter: ['data-tip'] });
  };
  grid.addEventListener('pointerdown', e => { finger = e.pointerType === 'touch'; });
  grid.addEventListener('click', e => {
    const cell = e.target.closest('.cell');
    if (!line || !finger || cell?.getAttribute('role') !== 'button') return;
    pick(cell);
    write();
  });
  return {
    /** The chart of a decision is drawn, anew or for the first time. `words`,
     *  as markup, stand in the line until a hand of this decision is picked. */
    show(el, decision, words) {
      if (decision !== at) pick(null);
      [line, at, hint] = [el, decision, words];
      write();
    },
    /** There is no chart. */
    clear() { line = at = null; pick(null); },
  };
}
