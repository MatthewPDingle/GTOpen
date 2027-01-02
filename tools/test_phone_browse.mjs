// Browse on a phone (web/js/phone_browse.js) and the bar over it
// (web/js/phone_bar.js): what the buttons and the list say, and that the page
// has every place they fill. How it looks needs a browser: see "The phone's
// page" in docs/agents/browse-and-page.md.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { actionButtons, roughPct, TOOLS, toolState } from '../web/js/phone_browse.js';
import { initPhoneBar } from '../web/js/phone_bar.js';

const read = file => readFileSync(new URL(`../web/${file}`, import.meta.url), 'utf8');
const html = read('index.html'), css = read('css/phone.css').replace(/\/\*[\s\S]*?\*\//g, '');

// ---- the tapped hand: a share never rounds to 0% or 100% unless it is ----
assert.deepEqual([0, 0.003, 0.005, 0.764, 0.994, 0.996, 1].map(roughPct), ['0%', '<1%', '1%', '76%', '99%', '>99%', '100%']);

// ---- the actions ----
{
  const act = (kind, label) => ({ kind, label }), colors = ['g', 'r', 'd', 'b', 'p'];
  const three = [act('check', 'Check'), act('bet', 'Bet 1.82 (33%)'), act('bet', 'Bet 4.12 (75%)')];
  const stats = [{ share: 0.171, ev: 2.1 }, { share: 0.7664, ev: null }, { share: 0.062, ev: 3 }];
  const [check, bet] = actionButtons(three, stats, colors);
  assert.deepEqual([check.name, check.size, check.share, check.was, check.color], ['Check', '', '17.1', '', 'g']);
  assert.deepEqual([bet.name, bet.size, bet.share], ['Bet 1.82', '33%', '76.6']);
  assert.match(bet.tip, /^Bet 1\.82 \(33%\): taken 76\.6% of the time here, average EV —\. A tap goes /);
  // with more of them a button is too narrow for both: the share of the pot is the name
  const many = [...three, act('bet', 'Bet 6.9 (125%)'), act('allin', 'All-in 97.5 (1773%)')];
  assert.deepEqual(actionButtons(many, many.map(() => stats[0]), colors).map(b => b.name + b.size),
    ['Check', 'Bet 33%', 'Bet 75%', 'Bet 125%', 'All-in']);
  // the play from before the locks stands beside what changed
  const was = actionButtons(three, stats, colors, [{ share: 0.3 }, { share: 0.7664 }, { share: 0.1 }]).map(b => b.was);
  assert.deepEqual(was, ['30.0%', '', '10.0%']);
}

// ---- the list behind the three dots ----
{
  const tool = part => TOOLS.find(t => t.part === part);
  const two = { np: 2, view: { board: ['Ks', '7h', '2d'] }, selectedCell: null, runoutsShow: () => false };
  const all = () => ({ textContent: '' }), none = () => null;
  assert.deepEqual(toolState(tool('graph'), two, none), { off: false, says: 'how strong each range is' });
  assert.deepEqual(toolState(tool('runouts'), two, all), { off: true, says: 'tap a hand first' });
  assert.equal(toolState(tool('runouts'), { ...two, view: { board: [1, 2, 3, 4, 5] } }, all).says, 'no card to come');
  assert.equal(toolState(tool('runouts'), { ...two, np: 3 }, all).says, 'two players only');
  assert.equal(toolState(tool('runouts'), { ...two, runoutsShow: () => true }, all).off, false);
  assert.equal(toolState(tool('why'), { ...two, np: 4 }, all).off, true);
  assert.equal(toolState(tool('best'), two, none).says, 'not at this point');
  assert.equal(toolState(tool('best'), { ...two, np: 3 }, none).says, 'two players only');
  // once a line was solved further, the list says how exact it is
  assert.equal(toolState(tool('further'), two, s => (s === '.sg-summary' ? { textContent: 'off by 0.31%' } : {})).says, 'off by 0.31%');
  assert.equal(new Set(TOOLS.map(t => t.name)).size, TOOLS.length);
}

// ---- the page has each place once, and a desktop window shows none of them ----
{
  const ids = ['phone-tab', 'phone-board', 'phone-pot', 'phone-solve', 'phone-more', 'phone-head', 'phone-tools', 'phone-hand', 'phone-acts', 'phone-shade'];
  for (const id of ids) {
    const tags = html.match(new RegExp(`<[^>]* id="${id}"[^>]*>`, 'g'));
    assert.equal(tags?.length, 1, id);
    assert.match(tags[0], /class="phone-only"/, `${id} is for a phone only`);
  }
  assert.match(css, /html:not\(\.phone\) \.phone-only \{ display: none !important; \}/);
  assert.ok(html.indexOf('css/phone.css') > html.indexOf('css/app.css'), 'its rules come after those they change');
  // every other rule is for a phone: it names .phone, or an element that only a phone has
  const rules = [...css.matchAll(/(?:^|[{}])\s*([^{}@]+)\{/g)].map(m => m[1].trim());
  assert.ok(rules.length > 100, 'the rules are read');
  for (const rule of rules) assert.match(rule, /\.phone|#phone-|\.p[ht]-|#topbar:has\(#status-pill/, rule);
  // a sheet that shows a tab of the desktop page finds that tab, and its tip
  for (const part of ['filters', 'why', 'compare', 'blockers', 'runouts']) {
    assert.match(html, new RegExp(`class="htab[^"]*" data-v="${part}"[^>]*data-tip="`), part);
  }
  const tabs = html.match(/<button class="tab[^>]*>/g);
  assert.equal(tabs.length, 6);
  for (const tab of tabs) assert.match(tab, /data-short="[A-Z][\w ]{3,11}"/, 'a name that fits beside the board and the pot');
}

// ---- the bar: one list at a time, and a tap beside it only closes it ----
{
  const element = () => {
    const on = new Set(), heard = {};
    return { heard, attrs: {}, textContent: '', setAttribute(k, v) { this.attrs[k] = v; }, addEventListener(ev, fn) { heard[ev] = fn; },
      classList: { toggle: (c, is) => (is ? on.add(c) : on.delete(c)), contains: c => on.has(c) } };
  };
  const tab = element(), solve = element(), bar = { ...element(), querySelector: s => ({ '#phone-tab': tab, '#phone-solve': solve }[s]) };
  const page = globalThis.document = element();
  const name = initPhoneBar(bar), open = () => ['tabs-open', 'solve-open'].filter(bar.classList.contains);
  const tap = inBar => {
    let went = true;
    page.heard.click({ target: { closest: () => (inBar ? bar : null) }, preventDefault() {}, stopPropagation() { went = false; } });
    return went;
  };
  name('Browse');
  assert.equal(tab.textContent, 'Browse');
  assert.ok(tap(false), 'nothing is open: a tap is the page\'s own');
  tab.heard.click();
  assert.deepEqual([open(), tab.attrs['aria-expanded']], [['tabs-open'], 'true']);
  solve.heard.click();
  assert.deepEqual([open(), tab.attrs['aria-expanded']], [['solve-open'], 'false']);
  assert.ok(tap(true), 'its own buttons work');
  assert.ok(!tap(false), 'a tap beside it goes no further');
  assert.deepEqual(open(), []);
  tab.heard.click();
  tab.heard.click();
  assert.deepEqual(open(), []);
  tab.heard.click();
  name('Setup');
  assert.deepEqual(open(), [], 'another tab is on screen');
}

console.log('phone browse: ok');
