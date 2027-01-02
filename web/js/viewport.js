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
// A normal phone, and a window as narrow as one, gets the phone's page:
// html.phone, with its rules in css/phone.css.
//
// This is a plain script, not a module, and index.html loads it in <head>:
// both have to be known before the page is first drawn.
// Test: node tools/test_viewport.mjs
(function (root) {
  // Just above the widest narrow-window rule in app.css (max-width: 1600px),
  // so the page is the one a full desktop window shows.
  var DESKTOP_WIDTH = 1640;
  // Short side of the screen in CSS pixels from which a device counts as a
  // tablet (Android's own line between phones and tablets).
  var TABLET_MIN = 600;
  var PHONE = 'width=device-width, initial-scale=1.0';
  // The windows that get the phone's page: as narrow as a phone, or as low as
  // one held sideways.
  var PHONE_PAGE = '(max-width: 760px), (max-width: 960px) and (max-height: 500px)';

  /** True when a screen of this size (CSS pixels) gets the desktop page. */
  function wantsDesktopPage(screenW, screenH) {
    if (!(screenW > 0) || !(screenH > 0)) return false;
    return Math.min(screenW, screenH) >= TABLET_MIN && screenW < DESKTOP_WIDTH;
  }

  /** The viewport tag's content for a screen of this size. */
  function viewportContent(screenW, screenH) {
    return wantsDesktopPage(screenW, screenH) ? 'width=' + DESKTOP_WIDTH : PHONE;
  }

  /** The scale at which the desktop page just fits a window this wide. */
  function fitScale(windowW) {
    if (!(windowW > 0)) return 0;
    // Rounded down: a hair too small still fits, a hair too big would scroll.
    return Math.floor(windowW / DESKTOP_WIDTH * 10000) / 10000;
  }

  var shown = null; // true while the desktop page is asked for

  // `live` is false for the first call, made before the page is drawn, and
  // true when the screen changes under an open page.
  function apply(live) {
    var doc = root.document, scr = root.screen;
    var meta = doc.querySelector('meta[name="viewport"]');
    if (!meta || !scr) return;
    var desktop = wantsDesktopPage(scr.width, scr.height);
    if (desktop === shown) return;
    shown = desktop;
    // app.css keeps the browser from enlarging some of the text on its own
    // while the page is shrunk (html.desktop-fit).
    doc.documentElement.classList.toggle('desktop-fit', desktop);
    var content = viewportContent(scr.width, scr.height);
    // A page that is already open keeps its zoom when only the width changes,
    // so unfolding the phone would leave it zoomed in on the top left corner.
    // Naming the scale once makes the browser zoom out to the whole page; the
    // scale is then taken out again, so that turning the device still fits.
    var vv = root.visualViewport;
    var scale = live === true && desktop && vv ? fitScale(vv.width * vv.scale) : 0;
    if (scale > 0) {
      meta.setAttribute('content', content + ', initial-scale=' + scale);
      root.setTimeout(function () {
        if (shown === true) meta.setAttribute('content', content);
      }, 0);
    } else if (meta.getAttribute('content') !== content) {
      meta.setAttribute('content', content);
    }
  }
  function onScreenChange() { apply(true); applyPhone(); }

  // Who wants to know when the phone's page comes and goes.
  var watchers = [], phone = false;
  var narrow = root.matchMedia ? root.matchMedia(PHONE_PAGE) : null;

  function applyPhone() {
    // (a tablet's window is narrow until the browser has read the new tag)
    var on = !!narrow && narrow.matches && shown !== true;
    if (on === phone) return;
    phone = on;
    root.document.documentElement.classList.toggle('phone', on);
    watchers.forEach(function (fn) { fn(on); });
  }

  /** Calls `fn(true)` while the phone's page is on and `fn(false)` while it is
   *  not: now, and whenever that changes. */
  function onPhone(fn) {
    watchers.push(fn);
    fn(phone);
  }

  root.GTOpenViewport = {
    DESKTOP_WIDTH: DESKTOP_WIDTH, TABLET_MIN: TABLET_MIN, PHONE_PAGE: PHONE_PAGE,
    wantsDesktopPage: wantsDesktopPage, viewportContent: viewportContent, fitScale: fitScale,
    onPhone: onPhone,
  };

  if (root.document) {
    apply(false);
    applyPhone();
    if (narrow) narrow.addEventListener('change', applyPhone);
    // Folding and unfolding change the screen's size.
    root.addEventListener('resize', onScreenChange);
    if (root.screen && root.screen.orientation && root.screen.orientation.addEventListener) {
      root.screen.orientation.addEventListener('change', onScreenChange);
    }
  }
})(typeof window !== 'undefined' ? window : globalThis);
