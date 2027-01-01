// A small page for tests: enough of the browser's document to run the real page
// code (web/js/*_view.js, practice.js, my_hands.js) in Node, without a package.
// It has elements with an HTML reader, simple selectors and events that bubble;
// nothing is laid out, so every box has the same made-up size.
//
//   import { El, reply, wait, until } from './mini_dom.mjs';
//   globalThis.fetch = async (url, opt) => reply(200, { … });
//   const { initPractice } = await import('../web/js/practice.js');
//
// Importing it sets document, window, localStorage and the rest: do that before
// the page code is imported.

const VOID = new Set(['br', 'img', 'input', 'hr', 'meta', 'link', 'path', 'circle', 'col', 'rect', 'line', 'use']);
const ENTITY = { amp: '&', lt: '<', gt: '>', quot: '"', '#39': "'", nbsp: '\u00a0', middot: '\u00b7' };
const camel = s => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
const decode = s => s.replace(/&(amp|lt|gt|quot|#39|nbsp|middot);/g, (_, e) => ENTITY[e]);
const encode = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
let focused = null;

class Text {
  constructor(data) { this.nodeType = 3; this.data = data; this.parent = null; }
  get textContent() { return this.data; }
  remove() { this.parent?._drop(this); }
}

export class El {
  constructor(tag = 'div') {
    Object.assign(this, {
      nodeType: 1, tag: tag.toLowerCase(), on: {}, nodes: [], parent: null, attrs: {}, disabled: false, hidden: false, files: [],
      offsetWidth: 100, offsetHeight: 20, offsetLeft: 0, offsetTop: 0, clientWidth: 1000, clientHeight: 500,
      scrollWidth: 100, scrollHeight: 100, scrollLeft: 0, scrollTop: 0,
    });
    this.dataset = new Proxy({}, { set: (t, k, v) => { t[k] = String(v); return true; } });
    this.style = { setProperty(k, v) { this[k] = v; }, removeProperty(k) { delete this[k]; }, getPropertyValue(k) { return this[k] ?? ''; } };
    const get = () => (this.attrs.class || '').split(/\s+/).filter(Boolean), put = list => { this.attrs.class = [...new Set(list)].join(' '); };
    this.classList = {
      add: (...x) => put([...get(), ...x]), remove: (...x) => put(get().filter(c => !x.includes(c))), contains: x => get().includes(x),
      toggle: (x, on = !get().includes(x)) => { put(on ? [...get(), x] : get().filter(c => c !== x)); return !!on; },
      [Symbol.iterator]: () => get()[Symbol.iterator](),
    };
  }
  get tagName() { return this.tag.toUpperCase(); }
  get id() { return this.attrs.id || ''; }
  set id(v) { this.attrs.id = v; }
  get className() { return this.attrs.class || ''; }
  set className(v) { this.attrs.class = String(v); }
  get isConnected() { return document.contains(this); }
  /** null in a part that is hidden, as in a browser: pages ask it "am I shown?". */
  get offsetParent() { for (let e = this; e; e = e.parent) if (e.classList?.contains('hidden')) return null; return this; }

  // ----- the tree -----
  get children() { return this.nodes.filter(n => n.nodeType === 1); }
  get childNodes() { return this.nodes; }
  get parentElement() { return this.parent; }
  get parentNode() { return this.parent; }
  get firstElementChild() { return this.children[0] || null; }
  get lastElementChild() { return this.children.at(-1) || null; }
  _beside(step) { const all = this.parent?.children || []; return all[all.indexOf(this) + step] || null; }
  get nextElementSibling() { return this._beside(1); }
  get previousElementSibling() { return this._beside(-1); }
  _drop(n) { this.nodes = this.nodes.filter(x => x !== n); n.parent = null; }
  _clear() { for (const n of this.nodes) n.parent = null; this.nodes = []; }
  _put(at, xs) {
    const list = xs.flatMap(x => (x == null ? [] : !x.nodeType ? [new Text(String(x))] : x.tag === '#frag' ? [...x.nodes] : [x]));
    for (const n of list) { n.parent?._drop(n); n.parent = this; }
    this.nodes.splice(at < 0 ? this.nodes.length : at, 0, ...list);
  }
  append(...x) { this._put(-1, x); }
  appendChild(n) { this._put(-1, [n]); return n; }
  prepend(...x) { this._put(0, x); }
  before(...x) { this.parent?._put(this.parent.nodes.indexOf(this), x); }
  after(...x) { this.parent?._put(this.parent.nodes.indexOf(this) + 1, x); }
  replaceChildren(...x) { this._clear(); this.append(...x); }
  insertBefore(n, ref) { this._put(ref ? this.nodes.indexOf(ref) : -1, [n]); return n; }
  remove() { this.parent?._drop(this); }
  replaceWith(...x) { this.before(...x); this.remove(); }
  insertAdjacentHTML(where, html) {
    const part = new El('#frag');
    readHtml(html, part);
    ({ beforeend: () => this.append(part), afterbegin: () => this.prepend(part), beforebegin: () => this.before(part), afterend: () => this.after(part) })[where]();
  }
  get textContent() { return this.nodes.map(n => n.textContent).join(''); }
  set textContent(v) { this._clear(); if (v !== '' && v != null) this.append(String(v)); }
  get innerHTML() { return this.nodes.map(n => (n.nodeType === 3 ? encode(n.data) : n.outerHTML)).join(''); }
  set innerHTML(html) { this._clear(); readHtml(String(html), this); }
  get outerHTML() {
    const attrs = [...Object.entries(this.attrs), ...Object.keys(this.dataset).map(k => [`data-${k}`, this.dataset[k]])];
    return `<${this.tag}${attrs.map(([k, v]) => ` ${k}="${encode(v)}"`).join('')}>${this.innerHTML}</${this.tag}>`;
  }

  // ----- attributes and form fields -----
  setAttribute(k, v) {
    if (k.startsWith('data-')) this.dataset[camel(k.slice(5))] = v;
    else { this.attrs[k] = String(v); if (k === 'disabled') this.disabled = true; }
  }
  getAttribute(k) { return (k.startsWith('data-') ? this.dataset[camel(k.slice(5))] : this.attrs[k]) ?? null; }
  hasAttribute(k) { return this.getAttribute(k) !== null; }
  removeAttribute(k) { if (k.startsWith('data-')) delete this.dataset[camel(k.slice(5))]; else delete this.attrs[k]; }
  toggleAttribute(k, on = !this.hasAttribute(k)) { if (on) this.setAttribute(k, ''); else this.removeAttribute(k); }
  get options() { return this.querySelectorAll('option'); }
  get selectedIndex() { return this.options.findIndex(o => o.value === this.value); }
  get selectedOptions() { return this.options.filter(o => o.value === this.value); }
  add(option) { this.append(option); }
  get value() {
    if (this._value !== undefined) return this._value;
    if (this.tag === 'select') return (this.options.find(o => 'selected' in o.attrs) || this.options[0])?.value ?? '';
    return this.attrs.value ?? (['option', 'textarea'].includes(this.tag) ? this.textContent : '');
  }
  set value(v) { this._value = String(v ?? ''); }
  get checked() { return this._checked ?? 'checked' in this.attrs; }
  set checked(v) { this._checked = !!v; }

  // ----- finding -----
  matches(sel) { return sel.split(',').some(s => fits(this, s.trim())); }
  closest(sel) { for (let e = this; e?.nodeType === 1; e = e.parent) if (e.matches(sel)) return e; return null; }
  contains(n) { for (; n; n = n.parent) if (n === this) return true; return false; }
  *_all() { for (const c of this.children) { yield c; yield* c._all(); } }
  querySelectorAll(sel) { return [...this._all()].filter(e => e.matches(sel.replace(/:scope\s*>?\s*/g, ''))); }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
  getElementById(id) { return this.querySelector('#' + id); }

  // ----- events -----
  addEventListener(type, fn) { (this.on[type] ||= []).push(fn); }
  removeEventListener(type, fn) { this.on[type] = (this.on[type] || []).filter(x => x !== fn); }
  /** Runs what listens to `type` here and above; resolves when all of it is done. */
  fire(type, init = {}) {
    let stop = false;
    const e = { type, target: this, preventDefault() { e.defaultPrevented = true; }, stopPropagation() { stop = true; }, stopImmediatePropagation() { stop = true; }, ...init };
    const runs = [];
    for (let n = this; n && !stop; n = n.parent) for (const fn of [...(n.on[type] || [])]) { e.currentTarget = n; runs.push(fn.call(n, e)); }
    return Promise.allSettled(runs);
  }
  dispatchEvent(event) { this.fire(event.type); return true; }
  /** A click by the user: nothing on a button that is off. */
  async click() { if (!this.disabled) await this.fire('click'); }
  focus() { focused = this; }
  blur() { if (focused === this) focused = null; }
  getBoundingClientRect() { return { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
  /** Empty in a part that is hidden or not on the page, as in a browser. */
  getClientRects() { return this.offsetParent && document.contains(this) ? [this.getBoundingClientRect()] : []; }
  getContext() { return new Proxy({}, { get: (t, k) => t[k] ?? (() => ({ width: 1, addColorStop() {} })) }); }
  scrollIntoView() {}
  scrollTo() {}
  setSelectionRange() {}
}

class Option extends El {
  constructor(text = '', value) { super('option'); this.textContent = text; if (value !== undefined) this.attrs.value = String(value); }
}

/** `html` as children of `root`. A cell, row, list item or option ends the one before it. */
function readHtml(html, root) {
  const part = /<!--[\s\S]*?-->|<\/([a-zA-Z][\w-]*)\s*>|<([a-zA-Z][\w-]*)((?:\s+[^\s=>/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+))?)*)\s*(\/?)>|([^<]+|<)/g;
  const attr = /([^\s=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
  let at = root;
  for (const [, close, open, attrs, alone, text] of html.matchAll(part)) {
    if (close) {
      let e = at;
      while (e !== root && e.tag !== close.toLowerCase()) e = e.parent;
      if (e !== root) at = e.parent;
    } else if (open) {
      const e = new El(open);
      for (const [, k, a, b, c] of (attrs || '').matchAll(attr)) e.setAttribute(k, decode(a ?? b ?? c ?? ''));
      if (['option', 'li', 'tr', 'td', 'th'].includes(e.tag) && at.tag === e.tag && at !== root) at = at.parent;
      e.parent = at;
      at.nodes.push(e);
      if (!VOID.has(e.tag) && !alone) at = e;
    } else if (text) at.append(decode(text));
  }
}

/** Selectors of tags, classes, ids, attributes and a few states, with " " and ">" between them. */
function fits(e, sel) {
  const parts = sel.replace(/\s*>\s*/g, ' > ').split(/\s+(?![^[]*\])/);
  if (!alone(e, parts.pop())) return false;
  for (let near = false; parts.length;) {
    const s = parts.pop();
    if (s === '>') { near = true; continue; }
    e = e.parent;
    while (!near && e && !(e.nodeType === 1 && alone(e, s))) e = e.parent;
    if (!e || e.nodeType !== 1 || !alone(e, s)) return false;
    near = false;
  }
  return true;
}
function alone(e, s) {
  const bit = /^([\w-]+|\*)|\.([\w-]+)|#([\w-]+)|\[([\w-]+)(?:([\^$*]?=)"?([^"\]]*)"?)?\]|:not\(([^)]*)\)|:([\w-]+)/g;
  for (const [, tag, cls, id, key, how, want, not, state] of s.matchAll(bit)) {
    const all = e.parent?.children || [], v = key && e.getAttribute(key);
    const ok = tag ? tag === '*' || e.tag === tag.toLowerCase() : cls ? e.classList.contains(cls) : id ? e.id === id
      : key ? v !== null && (!how || { '=': v === want, '^=': v.startsWith(want), '$=': v.endsWith(want), '*=': v.includes(want) }[how])
        : not ? !e.matches(not) : { disabled: e.disabled, checked: e.checked, 'first-child': all[0] === e, 'last-child': all.at(-1) === e, focus: focused === e }[state];
    if (!ok) return false;
  }
  return true;
}

// ----- the globals a page expects -----
const storage = () => {
  const m = new Map();
  return { getItem: k => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)), removeItem: k => m.delete(k), clear: () => m.clear() };
};
const doc = new El('#document'), html = new El('html'), head = new El('head'), body = new El('body');
html.append(head, body);
doc.append(html);
Object.assign(doc, {
  body, head, documentElement: html, visibilityState: 'visible', fonts: { ready: Promise.resolve() },
  createElement: tag => new El(tag), createElementNS: (_, tag) => new El(tag), createTextNode: t => new Text(t), createDocumentFragment: () => new El('#frag'),
});
Object.defineProperty(doc, 'activeElement', { get: () => focused || body });
const page = new El('#window'), nothing = class { observe() {} unobserve() {} disconnect() {} };
Object.assign(globalThis, {
  document: doc, window: globalThis, localStorage: storage(), sessionStorage: storage(), Element: El, HTMLElement: El, Node: El, Option,
  addEventListener: page.addEventListener.bind(page), removeEventListener: page.removeEventListener.bind(page),
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  ResizeObserver: nothing, IntersectionObserver: nothing, MutationObserver: nothing,
  requestAnimationFrame: fn => setTimeout(() => fn(performance.now()), 0), cancelAnimationFrame: clearTimeout,
  getComputedStyle: () => ({ getPropertyValue: () => '', fontSize: '10px', font: '10px x' }),
  CSS: { escape: s => s, supports: () => false }, confirm: () => true, scrollTo() {}, scrollX: 0, scrollY: 0, innerWidth: 1280, innerHeight: 800,
});

export const wait = ms => new Promise(done => setTimeout(done, ms));
/** Waits until `yes()` holds, for up to eight seconds. */
export async function until(what, yes) {
  for (let i = 0; i < 400; i++) { if (await yes()) return; await wait(20); }
  throw new Error(`never came to: ${what}`);
}
/** The words of an element as a reader sees them, one space between them. */
export const words = e => e.innerHTML.replace(/<[^>]*>/g, ' ').replace(/&(amp|lt|gt|quot);/g, (_, x) => ENTITY[x]).replace(/\s+/g, ' ').trim();
/** What `fetch` gives back. */
export const reply = (status, data) => {
  const text = JSON.stringify(data);
  return { ok: status < 400, status, headers: { get: () => 'application/json' }, json: async () => JSON.parse(text), text: async () => text };
};
