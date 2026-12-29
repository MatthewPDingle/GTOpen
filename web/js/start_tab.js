// Which tab does the page open on?
//
// A fresh open (the launcher, a new browser tab, a typed address) always
// lands on the Preflop Lab, whatever the server holds. A refresh of the page
// keeps the tab it was on, so nobody loses their place in Browse. A link to
// a Browse node (/#line=...) opens Browse.

export const TABS = ['preflop', 'setup', 'browse', 'reports', 'hands', 'practice'];
export const DEFAULT_TAB = 'preflop';
/** Where the tab in use is kept. sessionStorage: it lasts for a refresh of
 *  this browser tab and is not shared with other tabs or windows. */
export const TAB_STORE = 'gtopen.tab';

/**
 * The tab to show once the first status reply is in.
 *  - `navType`: how the page was reached, from the Navigation Timing API
 *    ('navigate', 'reload', 'back_forward', ...); only 'reload' is a refresh
 *  - `saved`: the tab kept in TAB_STORE, if any
 *  - `hasTree`: the server holds a built tree (Browse has something to show)
 *  - `deepLink`: the address names a Browse node
 */
export function startTab({ navType, saved, hasTree, deepLink } = {}) {
  if (deepLink && hasTree) return 'browse';
  if (navType !== 'reload' || !TABS.includes(saved)) return DEFAULT_TAB;
  // Browse with no tree has nothing to show (GTOpen was restarted meanwhile)
  if (saved === 'browse' && !hasTree) return DEFAULT_TAB;
  return saved;
}
