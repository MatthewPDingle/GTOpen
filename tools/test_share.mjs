// Tests for the SHARE SOLVES top-bar item and panel (web/js/share.js).
//   node tools/test_share.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { itemView, countsText, countsTip, nameProblem, sentRows, SHARE_LEVEL, OWN_LEVEL } from '../web/js/share.js';
import { NEEDS_SERVER_LEVEL } from '../web/js/version.js';

const off = { on: false, name: '', sender: '', postflop: true, reports: true, hands: true, pool: false, waiting: 0, ready: 0, sent_examples: 0, sent_files: 0, too_big: 0, solving: '', error: '', elsewhere: false };
const on = { ...off, on: true, sender: 'anon-0123456789abcdef' };

// off: says so, and nothing more
{
  for (const st of [off, null, undefined, {}]) {
    const v = itemView(st);
    assert.equal(v.on, false);
    assert.equal(v.label, 'Share solves');
    assert.equal(v.note, '');
    assert.match(v.tip, /^Off\./);
  }
}

// on: the count sent; while flops wait or one is on the solver, that instead
{
  let v = itemView({ ...on, sent_examples: 1214 });
  // the label is the same on and off (the user's wish): the light says which
  assert.deepEqual([v.on, v.busy, v.label, v.note], [true, false, 'Share solves', '1,214 sent']);
  assert.match(v.tip, /as you solved it/);
  assert.match(v.tip, /Nothing is solved twice/);
  v = itemView({ ...on, waiting: 41, sent_examples: 7 });
  assert.deepEqual([v.busy, v.note], [false, '41 waiting']);
  assert.match(v.tip, /41 flops wait/);
  assert.match(itemView({ ...on, waiting: 1 }).tip, /1 flop waits/);
  // a shared solve keeps the GPU busy: the bar says so and whose it is
  v = itemView({ ...on, waiting: 41, solving: 'AsKd7c' });
  assert.deepEqual([v.busy, v.note], [true, 'solving · 41 to go']);
  assert.match(v.tip, /for the public pool/);
  assert.match(v.tip, /AsKd7c/);
  assert.match(v.tip, /stops the moment you solve something/);
  assert.equal(itemView({ ...on, waiting: 1, solving: 'AsKd7c' }).note, 'solving 1 flop');
  // a failed send is a note in the tooltip, never a box
  v = itemView({ ...on, error: 'the relay answered 503' });
  assert.equal(v.error, true);
  assert.match(v.tip, /the relay answered 503/);
  assert.match(v.tip, /tried again by itself/);
  assert.equal(itemView(on).error, false);
}

// the panel's counts
{
  const text = st => countsText(st).map(p => p[0]).join('');
  assert.equal(text(on), '0 sent');
  assert.equal(text({ ...on, sent_examples: 214 }), '214 sent');
  assert.equal(text({ ...on, sent_examples: 214, waiting: 3, ready: 4 }), '214 sent · 7 waiting');
  assert.equal(text(null), '0 sent');
  assert.deepEqual(countsText({ ...on, sent_examples: 5 })[0], ['5', true]);
  const tip = countsTip({ ...on, waiting: 3, ready: 4, too_big: 2, elsewhere: true });
  assert.match(tip, /3 flops still to solve/);
  assert.match(tip, /4 solved, sent with the next file/);
  assert.match(tip, /2 left out: too big/);
  assert.match(tip, /other GTOpen window/);
  assert.match(tip, /anon-0123456789abcdef/);
  assert.equal(countsTip(off), '');
}

// a public name: optional, and only what a folder name can hold
{
  for (const ok of ['', '  ', 'Pan', 'River_Rat-7', 'a'.repeat(32)]) assert.equal(nameProblem(ok), '', ok);
  for (const bad of ['two words', 'a/b', '../x', '<b>', 'é', 'a'.repeat(33)]) assert.notEqual(nameProblem(bad), '', bad);
}

// the list of what was sent: names as text, never as markup
{
  assert.match(sentRows(null), /Nothing has been sent yet/);
  assert.match(sentRows({ files: [] }), /Nothing has been sent yet/);
  const html = sentRows({ files: [{ name: 'b1796944463-85cc', examples: 25 }, { name: '<img src=x>', examples: 1 }] });
  assert.match(html, /href="\/api\/share\/sent\/file\?name=b1796944463-85cc"/);
  assert.match(html, /25 flops/);
  assert.match(html, /1 flop</);
  assert.ok(!html.includes('<img'));
}

// the page needs a server that has the switch, and says what is sent beside it
{
  assert.ok(NEEDS_SERVER_LEVEL >= SHARE_LEVEL);
  const page = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  const panel = page.slice(page.indexOf('id="share-panel"'), page.indexOf('<!-- Loaded spot'));
  for (const id of ['share-item', 'share-label', 'share-light', 'share-note', 'share-switch', 'share-switch-word',
    'share-name', 'share-name-note', 'share-postflop', 'share-reports', 'share-hands', 'share-counts', 'share-warn',
    'share-sent-open', 'share-sent', 'share-pool', 'share-pool-row', 'share-pool-word', 'share-old']) assert.ok(page.includes(`id="${id}"`), id);
  assert.ok(NEEDS_SERVER_LEVEL >= OWN_LEVEL && OWN_LEVEL > SHARE_LEVEL);
  // what is sent is said in full: the user's own bet sizes, and what My Hands gives away
  assert.match(panel, /NEVER SENT<\/i><span>Hand histories, your cards, turn and river cards, screen names, dates\./);
  assert.match(panel, /SENT<\/i><span>The flop, both ranges, pot, stacks, rake, the bet sizes of your solve and the solved values\./);
  assert.match(panel, /From My Hands the flop you played is sent with its pot and stacks, and the bet sizes of that solve include the sizes that were bet in the hand\./);
  assert.match(panel, /Nothing is solved a second time/);
  // the second solve on the pool's sizes is an option, never ticked for the user
  assert.match(panel, /<input id="share-pool" type="checkbox"> Solve each spot once more/);
  assert.match(panel, /Anonymous unless you give a name/);
  assert.match(panel, /No account is needed/);
  // the switch is beside those lines, not inside the Set up opener
  assert.ok(panel.indexOf('id="share-switch"') < panel.indexOf('<details'));
  assert.ok(!/token|password|Hugging Face/i.test(panel), 'nothing to sign in to');
}

console.log('share: ok');
