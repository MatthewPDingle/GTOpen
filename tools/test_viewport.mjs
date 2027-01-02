// Which screens get the desktop page shrunk to fit (web/js/viewport.js).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const src = readFileSync(new URL('../web/js/viewport.js', import.meta.url), 'utf8');
const PHONE = 'width=device-width, initial-scale=1.0';

// The page loads it as a plain script; here it runs once with no page at all
// (the rules only) and then against a stand-in page.
const bare = {};
vm.runInNewContext(src, bare);
const V = bare.GTOpenViewport;
const DESKTOP = `width=${V.DESKTOP_WIDTH}`;

// An unfolded Galaxy Z Fold, upright and on its side: the desktop page.
assert.equal(V.viewportContent(802, 890), DESKTOP);
assert.equal(V.viewportContent(890, 802), DESKTOP);
// Tablets too.
assert.equal(V.viewportContent(768, 1024), DESKTOP);
assert.equal(V.viewportContent(1366, 1024), DESKTOP);
assert.equal(V.viewportContent(600, 960), DESKTOP);
// A normal phone, upright and on its side, and a foldable's cover screen:
// left as they were.
assert.equal(V.viewportContent(412, 915), PHONE);
assert.equal(V.viewportContent(915, 412), PHONE);
assert.equal(V.viewportContent(384, 900), PHONE);
assert.equal(V.viewportContent(599, 960), PHONE);
// A screen already as wide as the desktop page needs no shrinking.
assert.equal(V.viewportContent(1640, 1000), PHONE);
assert.equal(V.viewportContent(1920, 1080), PHONE);
// A browser that reports no screen size.
assert.equal(V.viewportContent(0, 0), PHONE);
assert.equal(V.viewportContent(undefined, undefined), PHONE);

// The desktop page has to be wider than every narrow-window rule in app.css,
// or the shrunk page would still be a narrow one.
const css = readFileSync(new URL('../web/css/app.css', import.meta.url), 'utf8');
const widest = Math.max(...[...css.matchAll(/max-width:\s*(\d+)px\s*\)/g)].map(m => +m[1]));
assert.ok(widest >= 1600, 'the narrow-window rules were found');
assert.ok(V.DESKTOP_WIDTH > widest, `desktop page (${V.DESKTOP_WIDTH}px) is wider than the widest narrow-window rule (${widest}px)`);
assert.match(css, /html\.desktop-fit\s*\{[^}]*text-size-adjust:\s*100%/);

// index.html loads it in <head>, after the viewport tag and before the styles,
// so the width and the phone's page are known before the page is first drawn.
const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
const head = html.slice(0, html.indexOf('</head>'));
const at = s => { const i = head.indexOf(s); assert.ok(i >= 0, `${s} is in <head>`); return i; };
assert.ok(at('<meta name="viewport"') < at('<script src="js/viewport.js"></script>'));
assert.ok(at('<script src="js/viewport.js"></script>') < at('<link rel="stylesheet" href="css/app.css">'));
assert.ok(head.includes(`<meta name="viewport" content="${PHONE}">`), 'the tag starts out as the phone one');

// The scale that fits the desktop page into a window, rounded down.
assert.equal(V.fitScale(802), 0.489);
assert.equal(V.fitScale(890), 0.5426);
assert.ok(V.fitScale(802) * V.DESKTOP_WIDTH <= 802);
assert.equal(V.fitScale(0), 0);
assert.equal(V.fitScale(undefined), 0);

// Against a stand-in page: the tag and the class follow the screen, also when
// the device is folded, unfolded or turned while the page is open.
function fakePage(w, h, narrow = null) {
  const classes = new Set();
  const meta = { content: PHONE, writes: [],
    getAttribute() { return this.content; },
    setAttribute(_, v) { this.content = v; this.writes.push(v); } };
  const handlers = {};
  const later = [];
  const win = {
    screen: { width: w, height: h, orientation: { addEventListener: (ev, fn) => { handlers.turn = fn; } } },
    // What a phone browser reports: the window's width is width x scale.
    visualViewport: { width: w, scale: 1 },
    document: {
      querySelector: sel => (sel === 'meta[name="viewport"]' ? meta : null),
      documentElement: { classList: { toggle: (c, on) => (on ? classes.add(c) : classes.delete(c)) } },
    },
    addEventListener: (ev, fn) => { handlers[ev] = fn; },
    setTimeout: fn => { later.push(fn); },
  };
  win.window = win;
  if (narrow) win.matchMedia = query => (assert.equal(query, V.PHONE_PAGE), narrow);
  vm.runInNewContext(src, win);
  const settle = () => { while (later.length) later.shift()(); };
  const setScreen = (sw, sh, vvW, vvScale) => {
    win.screen.width = sw; win.screen.height = sh;
    win.visualViewport.width = vvW; win.visualViewport.scale = vvScale;
  };
  return { win, meta, classes, handlers, settle, setScreen };
}

// Opened unfolded: the width alone, so the browser fits the page itself.
let p = fakePage(802, 890);
assert.deepEqual(p.meta.writes, [DESKTOP]);
assert.ok(p.classes.has('desktop-fit'));

// Folded with the page open: back to the phone page at its normal size.
p.setScreen(384, 900, 1640 * 384 / 802, 0.489 * 802 / 384);
p.handlers.resize();
p.settle();
assert.equal(p.meta.content, PHONE);
assert.ok(!p.classes.has('desktop-fit'));

// Unfolded again, on its side: the scale is named once, so the open page zooms
// out to the whole desktop page, and then taken out again.
p.setScreen(890, 802, 890, 1);
p.handlers.turn();
assert.equal(p.meta.content, `${DESKTOP}, initial-scale=0.5426`);
p.settle();
assert.equal(p.meta.content, DESKTOP);
assert.ok(p.classes.has('desktop-fit'));

// Turned upright, a zoom, the address bar sliding away: the screen is still a
// tablet's, so the tag is not written again.
const writes = p.meta.writes.length;
p.setScreen(802, 890, 600, 1.3367);
p.handlers.resize();
p.handlers.turn();
p.settle();
assert.equal(p.meta.writes.length, writes);

// Folded before the scale was taken out again: the phone tag stays.
p = fakePage(384, 900);
p.setScreen(802, 890, 802, 1);
p.handlers.resize();
p.setScreen(384, 900, 384, 1);
p.handlers.resize();
p.settle();
assert.equal(p.meta.content, PHONE);

// A normal phone: the tag keeps saying what index.html says, in both directions.
p = fakePage(412, 915);
p.setScreen(915, 412, 915, 1);
p.handlers.resize();
p.settle();
assert.ok(p.meta.writes.every(w => w === PHONE));
assert.equal(p.meta.content, PHONE);
assert.ok(!p.classes.has('desktop-fit'));

// The phone's page (html.phone): known before the page is drawn, and who asked
// is told at once and when a window gets narrow or wide.
{
  const window_ = matches => ({ matches, addEventListener(ev, fn) { assert.equal(ev, 'change'); this.change = fn; } });
  const narrow = window_(true), told = [];
  p = fakePage(390, 844, narrow);
  assert.ok(p.classes.has('phone'));
  p.win.GTOpenViewport.onPhone(on => told.push(on));
  narrow.change();
  assert.deepEqual(told, [true], 'told now, and not again while nothing changed');
  narrow.matches = false;
  narrow.change();
  assert.ok(!p.classes.has('phone'));
  assert.deepEqual(told, [true, false]);
  // a tablet's window is narrow too until the browser has read the new tag
  assert.ok(!fakePage(820, 1180, window_(true)).classes.has('phone'));
  // folded with the page open: the phone's page as soon as the screen is a phone's
  p = fakePage(802, 890, window_(true));
  p.setScreen(384, 900, 384, 1);
  p.handlers.resize();
  assert.ok(p.classes.has('phone'));
}

console.log('viewport: ok');
