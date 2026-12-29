// A browser that is set to keep no site data.
//
// Such a browser refuses localStorage itself, not only what is written there.
// The page stopped where it first asked for it: the scenario list and Practice
// stayed empty and most buttons did nothing. Here it gets a stand-in, which
// remembers until the page is refreshed or closed.
//
// This is a plain script, not a module, and index.html loads it in <head>: it
// has to run before anything asks. A browser that keeps data keeps its own.
// Test: node tools/test_storage_off.mjs
(function (root) {
  ['localStorage', 'sessionStorage'].forEach(function (name) {
    try {
      root[name].getItem('');
      return;
    } catch (e) { /* refused (Chrome), or not there at all (Firefox) */ }
    var kept = new Map();
    Object.defineProperty(root, name, { configurable: true, value: {
      getItem: function (key) { return kept.has(String(key)) ? kept.get(String(key)) : null; },
      setItem: function (key, value) { kept.set(String(key), String(value)); },
      removeItem: function (key) { kept.delete(String(key)); },
    } });
  });
})(typeof window !== 'undefined' ? window : globalThis);
