// The desktop page on tablets and unfolded foldable phones.
//
// A phone or tablet browser lays the page out at the screen's width in CSS
// pixels: about 800 on an unfolded Galaxy Z Fold, however many real pixels the
// screen has. At that width the narrow-window rules in app.css take over (the
// header folds onto several rows, the side panels drop under the hand grid).
// On a screen of tablet size this file asks the browser for the desktop page
// instead, laid out DESKTOP_WIDTH wide and shrunk to fit the screen, so the
// screen's resolution is used for the full layout. Pinch to zoom still works.
//
// Left alone: a normal phone (short side under TABLET_MIN, which includes a
// foldable's cover screen), and every desktop browser, which ignores the
// viewport tag whatever it says.
//
// This is a plain script, not a module, and index.html loads it in <head>:
// the width has to be set before the page is first drawn.
// Test: node tools/test_viewport.mjs
(function (root) {
  // Just above the widest narrow-window rule in app.css (max-width: 1600px),
  // so the page is the one a full desktop window shows.
  var DESKTOP_WIDTH = 1640;
  // Short side of the screen in CSS pixels from which a device counts as a
  // tablet (Android's own line between phones and tablets).
  var TABLET_MIN = 600;
  var PHONE = 'width=device-width, initial-scale=1.0';

  /** True when a screen of this size (CSS pixels) gets the desktop page. */
  function wantsDesktopPage(screenW, screenH) {
    if (!(screenW > 0) || !(screenH > 0)) return false;
    return Math.min(screenW, screenH) >= TABLET_MIN && screenW < DESKTOP_WIDTH;
  }

  /** The viewport tag's content for a screen of this size. */
  function viewportContent(screenW, screenH) {
    return wantsDesktopPage(screenW, screenH) ? 'width=' + DESKTOP_WIDTH : PHONE;
  }

  function apply() {
    var doc = root.document, scr = root.screen;
    var meta = doc.querySelector('meta[name="viewport"]');
    if (!meta || !scr) return;
    var desktop = wantsDesktopPage(scr.width, scr.height);
    var content = viewportContent(scr.width, scr.height);
    if (meta.getAttribute('content') !== content) meta.setAttribute('content', content);
    // app.css keeps the browser from enlarging some of the text on its own
    // while the page is shrunk (html.desktop-fit).
    doc.documentElement.classList.toggle('desktop-fit', desktop);
  }

  root.GTOpenViewport = {
    DESKTOP_WIDTH: DESKTOP_WIDTH, TABLET_MIN: TABLET_MIN,
    wantsDesktopPage: wantsDesktopPage, viewportContent: viewportContent, apply: apply,
  };

  if (root.document) {
    apply();
    // Folding, unfolding and turning the device change the screen's size.
    root.addEventListener('resize', apply);
    if (root.screen && root.screen.orientation && root.screen.orientation.addEventListener) {
      root.screen.orientation.addEventListener('change', apply);
    }
  }
})(typeof window !== 'undefined' ? window : globalThis);
