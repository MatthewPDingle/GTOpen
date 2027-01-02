// The bar at the top of a phone (css/phone.css): one row with the name of the
// open tab, which opens the list of all six over the page. Under the list stand
// SHARE SOLVES, the version and the note to restart. On the other tabs the
// solve and its status stay at the right; Browse needs that room for the board
// and the pot (phone_browse.js), so there they open from a dot in the colour of
// the status. Nothing is moved: the bar grows by the rows it shows (.tabs-open,
// .solve-open).

/** `bar` is #topbar. Returns the function that names the open tab. */
export function initPhoneBar(bar) {
  const tab = bar.querySelector('#phone-tab'), solve = bar.querySelector('#phone-solve');
  const parts = [[tab, 'tabs-open'], [solve, 'solve-open']];
  /** Opens one of the two, or with null closes both. */
  const open = which => parts.forEach(([button, name]) => {
    bar.classList.toggle(name, button === which);
    button.setAttribute('aria-expanded', String(button === which));
  });
  parts.forEach(([button, name]) =>
    button.addEventListener('click', () => open(bar.classList.contains(name) ? null : button)));
  // a tap beside it closes it and does nothing else there
  document.addEventListener('click', e => {
    if (!parts.some(([, name]) => bar.classList.contains(name)) || e.target.closest('#topbar, #spot-strip, #share-panel')) return;
    e.preventDefault();
    e.stopPropagation();
    open(null);
  }, true);
  document.addEventListener('keydown', e => { if (e.key === 'Escape') open(null); });
  return name => {
    tab.textContent = name;
    open(null);
  };
}
