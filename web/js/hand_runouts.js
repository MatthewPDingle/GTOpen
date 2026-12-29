// Browse's RUNOUTS tab: one hand on every turn and river that can still come
// (POST /api/hand_runouts, worked out in crates/solver/src/hand_runouts.rs).
//
// Rows are turn cards, columns are river cards; with the turn on the table
// there is one row. The same cells show the hand's most common line or the
// chips it puts in. A click on a cell goes to the hand's last decision there.

import { cardHtml } from './cards.js';

const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/** The first server that has the map (SERVER_LEVEL, crates/server/src/version.rs). */
const MAP_LEVEL = 64;
const STREETS = ['Flop', 'Turn', 'River'];

// A line has the colour of what the hand does last, as Browse paints it, and
// lines that end alike take the next shade. Browse has one green for a check
// and a call, which never meet at one decision; here they do, so a call is
// yellow. Picked so that any two can be told apart, also by a reader who
// mixes up red and green.
const SHADES = {
  fold: ['#4a78c8', '#80b3fc'],
  check: ['#5ca75f', '#a3f5ad', '#437126'],
  call: ['#f0cf5a', '#a57f18'],
  bet: ['#c24345', '#e59c98', '#7c3134', '#d16ca6'],
  raise: ['#f09c14', '#d16ca6'],
  allin: ['#7c3134', '#d16ca6'],
  none: ['#8a8a8a'],
};
/** Lines past the first few, together (and hatched: see .hr-rest in app.css). */
const REST = '#575757';
const FEW = 8;
// Amounts: one colour, from dark (the least on the map) to light (the most).
const HEAT = [[66, 46, 28], [242, 140, 38], [255, 224, 166]];

const TIPS = {
  line: 'What this hand does on every turn and river that can still come. At each of its decisions the line takes the action the hand takes most often (its own actions are in white), ' +
    'then the other player\'s most common answer to it. A fold by the other player would end the hand before the river, ' +
    'so while cards are still to come the line goes on with that player\'s most common way to stay in. The colour is what the hand does last. Click a runout to go there.',
  chips: 'How much more this hand puts into the pot from here to the end, on average over everything that can happen on that turn and river, folds included. ' +
    'A last bet nobody calls counts too, as in "in" above the grid. Click a runout to go there.',
};

/** Whether there is a map at this point: two players, a card still to come,
 *  and a server that has it. */
export function runoutMapShows(view, level) {
  return view?.players?.length === 2 && (level ?? 0) >= MAP_LEVEL &&
    (view.node_type === 'chance' || (view.node_type === 'action' && view.street < 2));
}

/** A colour for each line of a map; the ones that share REST are "other lines". */
export function lineColors(legend) {
  const used = new Set();
  return legend.map((line, k) => {
    const own = k < FEW && (SHADES[line.kind] || []).find(c => !used.has(c));
    if (!own) return REST;
    used.add(own);
    return own;
  });
}

/** The shade of an amount between the least and the most on the map. */
export function heatColor(x, least, most) {
  const t = most - least > 1e-9 ? Math.max(0, Math.min(1, (x - least) / (most - least))) * (HEAT.length - 1) : 1;
  const k = Math.min(HEAT.length - 2, Math.floor(t));
  return `rgb(${HEAT[k].map((c, i) => Math.round(c + (HEAT[k + 1][i] - c) * (t - k))).join(', ')})`;
}

/** A line street by street: [{ street, words: [{ text, own }] }]. Its words
 *  and its steps go side by side, a step without a word being a card. The
 *  first player opens every street, and the two take turns. */
export function lineStreets(line, spot) {
  const words = line.label.split(/ · | \| /), out = [];
  let { street, actor } = spot, k = 0;
  for (const step of line.steps) {
    if (step == null) {
      street += 1;
      actor = 0;
      continue;
    }
    if (out.at(-1)?.street !== street) out.push({ street, words: [] });
    out.at(-1).words.push({ text: words[k++], own: actor === spot.player });
    actor = 1 - actor;
  }
  return out;
}

/** Where a click on a runout goes: along its line, to the last thing the hand
 *  decides once the line's last card is out. With nothing left to decide by
 *  then (all in), to the end of the line. */
export function runoutPath(line, spot, cards) {
  const path = spot.path.slice();
  let { actor } = spot, dealt = 0, last = null;
  for (const step of line.steps) {
    if (step == null) {
      path.push({ type: 'card', card: cards[dealt++] });
      actor = 0;
      last = null;
      continue;
    }
    if (actor === spot.player) last = path.length;
    path.push({ type: 'action', index: step });
    actor = 1 - actor;
  }
  return last == null ? path : path.slice(0, last);
}

const pct = x => (x > 0 && x < 0.0005 ? '<0.1%' : `${(x * 100).toFixed(x > 0 && x < 0.0995 ? 1 : 0)}%`);
const chips = x => x.toFixed(x >= 100 ? 0 : x >= 10 ? 1 : 2);
const card = c => (/^[2-9TJQKA][cdhs]$/.test(c) ? cardHtml(c) : esc(c));
const hand = name => name.match(/../g).map(card).join('');
const wordsHtml = words => words.map(w => (w.own ? `<b>${esc(w.text)}</b>` : esc(w.text))).join(' · ');

export class RunoutMap {
  /** `ask(path, player, hand)` reads a map, `go(path)` moves Browse there. */
  constructor({ ask, go }) {
    Object.assign(this, { ask, go });
    this.show = 'line';   // 'line' | 'chips'
    this.picked = null;   // the combo the user chose ("AsKs"), while it is one of the hand's
    this.asked = 0;       // counts requests: an answer to an older one is not shown
    this.drop();
  }

  /** Forgets the map: another spot was loaded. */
  drop() {
    this.asked++;
    Object.assign(this, { spot: null, combo: null, data: null, picked: null, old: false });
  }

  /** Shows the map of `spot` in `host`. Called on every repaint of the panel,
   *  so a map that is up to date is left as it is.
   *  `spot`: { hand, view, path, player, street, actor, combos: [{ name,
   *  faint }] }, where `hand` is the grid's ("AKs"), `view` what Browse last
   *  read (another one: the numbers may have changed), `street` the one being
   *  played and `actor` who is to act. */
  render(host, spot) {
    if (!this.el) this.build();
    if (host.firstElementChild !== this.el) host.replaceChildren(this.el);
    const has = name => spot.combos.some(c => c.name === name);
    if (this.picked && !has(this.picked)) this.picked = null;
    const combo = this.picked || (spot.combos.find(c => !c.faint) || spot.combos[0])?.name || null;
    const was = this.spot;
    if (was && was.view === spot.view && was.player === spot.player && was.hand === spot.hand && this.combo === combo) return;
    const same = was && this.combo === combo && was.player === spot.player &&
      JSON.stringify(was.path) === JSON.stringify(spot.path);
    Object.assign(this, { spot, combo });
    this.paintTop();
    if (combo) return this.load(!same);
    this.asked++;
    this.data = null;
    this.say(`${spot.hand} is not in range here`);
  }

  /** Asks for the map. `other`: the one on screen is another hand's, or of
   *  another point; it stays, faded and out of reach, until the new one is
   *  there (without it the page would be shorter for a moment, and jump). */
  async load(other = true) {
    const mine = ++this.asked, { spot, combo } = this;
    if (!this.data) this.say('');
    if (other || !this.data) {
      this.old = true;
      this.el.classList.add('busy');
      this.letGo();
    }
    let data;
    try {
      data = await this.ask(spot.path, spot.player, combo);
    } catch (e) {
      if (mine !== this.asked) return;
      this.data = null;
      this.say(`This map could not be worked out: ${e.detail || e.message}`, true);
      return;
    }
    if (mine !== this.asked) return;
    this.data = data;
    this.paint();
  }

  // ----- drawing -----

  build() {
    this.el = document.createElement('div');
    this.el.className = 'hr';
    this.el.innerHTML = '<div class="hr-top"></div><p class="hr-note" role="status"></p>' +
      '<p class="hr-axes"></p><div class="hr-scroll"><div class="hr-map" role="group" data-tip-follow-pointer></div></div><div class="hr-key"></div><div class="hr-card"></div>';
    const part = name => this.el.querySelector(`.hr-${name}`);
    Object.assign(this, { top: part('top'), note: part('note'), axes: part('axes'), scroll: part('scroll'), map: part('map'), key: part('key'), card: part('card') });
    this.el.addEventListener('click', e => this.onClick(e));
    this.el.addEventListener('mouseover', e => this.onOver(e));
    // (after a tap a browser may put the mouse back where it was: nobody has left)
    this.el.addEventListener('mouseleave', () => { if (!this.touch) this.letGo(); });
    this.el.addEventListener('focusin', e => this.onFocus(e));
    this.el.addEventListener('keydown', e => this.onKey(e));
    this.el.addEventListener('pointerdown', e => { this.touch = e.pointerType === 'touch'; });
    this.el.addEventListener('pointermove', e => { if (e.pointerType && e.pointerType !== 'touch') this.touch = false; });
    this.scroll.addEventListener('scroll', () => this.tell(null));
  }

  /** A message in place of the map, with a way to ask again after an error. */
  say(text, again = false) {
    this.old = false;
    this.el.classList.remove('busy');
    this.el.classList.toggle('bare', !this.data);
    if (!this.data) this.letGo();
    this.note.innerHTML = esc(text) + (again ? ' <button type="button" class="btn ghost xs" data-again>try again</button>' : '');
  }

  paintTop() {
    const { combos } = this.spot;
    const views = [['line', 'MOST COMMON LINE'], ['chips', 'AMOUNT PUT IN']];
    this.top.innerHTML = !combos.length ? '' : '<div class="hr-combos" role="group" aria-label="Which combo">' + combos.map(c =>
      `<button type="button" data-combo="${esc(c.name)}" class="${c.name === this.combo ? 'on' : ''}${c.faint ? ' faint' : ''}" aria-pressed="${c.name === this.combo}">${hand(c.name)}</button>`).join('') + '</div>' +
      '<div class="seg">' + views.map(([v, name]) =>
        `<button type="button" data-show="${v}" class="${v === this.show ? 'active' : ''}" aria-pressed="${v === this.show}">${name}</button>`).join('') + '</div>' +
      `<button type="button" class="info-dot" data-tip-click aria-label="What the map shows" data-tip="${esc(TIPS[this.show])}">?</button>`;
  }

  paint() {
    const { data, spot } = this;
    if (!data.legend.length) {
      this.data = null;
      return this.say('The other player has no hand left that gets here, so there is nothing to play out.');
    }
    if (data.legend.every(l => l.steps.every(s => s == null))) {
      this.data = null;
      return this.say('Nothing is left to decide: the cards that come are all that matters now.');
    }
    this.say(data.reach_prob < 0.005
      ? `This hand gets here only ${pct(data.reach_prob)} of the time, so its play from here is a rough answer.` : '');
    this.layCells();
    this.colors = lineColors(data.legend);
    const amounts = data.added_put_in.filter(x => x != null);
    this.least = Math.min(...amounts);
    this.most = Math.max(...amounts);
    this.cells.forEach((cell, at) => {
      if (data.line_idx[at] == null) return;
      cell.style.backgroundColor = this.colorAt(at);
      cell.classList.toggle('hr-rest', this.colorAt(at) === REST);
    });
    this.only(null);
    this.key.innerHTML = this.show === 'line' ? this.linesHtml() : this.scaleHtml();
    // new numbers under a pointer that stays where it was
    if (this.tip) this.hang(this.tip.el, this.tip.at);
    if (this.tapped != null) this.tell(this.tapped);
    const first = lineStreets(data.legend[0], spot).map(s => `${STREETS[s.street]}: ${s.words.map(w => w.text).join(', ')}`).join('; ');
    this.map.setAttribute('aria-label', `${data.hand} on every ${data.streets_left === 2 ? 'turn and river' : 'river'}. ` +
      `Most common line: ${first}. It puts in ${chips(this.least)} to ${chips(this.most)} from here on.`);
  }

  /** The empty map: one row of rivers for each turn. Kept while its cards stay
   *  the same, so a repaint takes nothing away from under the pointer. */
  layCells() {
    const { cards, streets_left: left, line_idx: lines } = this.data;
    const key = `${cards.join('')} ${lines.map(l => (l == null ? '-' : '+')).join('')}`;
    if (this.laid === key) return;
    this.laid = key;
    this.letGo();
    // a rank's cards stand together, and its letter is on the first of them
    const first = cards.map((c, k) => k === 0 || cards[k - 1][0] !== c[0]);
    const side = (c, k, cls) => `<b class="${cls}${first[k] ? ' g' : ''}">${first[k] ? esc(c[0]) : ''}<u class="suit-${esc(c[1])}"></u></b>`;
    const row = t => cards.map((c, r) => {
      const at = t * cards.length + r;
      return `<i class="hr-c${first[r] ? ' g' : ''}${lines[at] == null ? ' x' : ''}"${lines[at] == null ? '' : ` data-at="${at}"`}></i>`;
    }).join('');
    this.axes.textContent = left === 2 ? 'turn \u2193 \u00a0 river \u2192' : 'river \u2192';
    this.map.innerHTML = `<div class="hr-row hr-cols"><b class="hr-side"></b>${cards.map((c, k) => side(c, k, 'hr-col')).join('')}</div>` +
      (left === 2 ? cards.map((c, t) => `<div class="hr-row${first[t] ? ' g' : ''}">${side(c, t, 'hr-side')}${row(t)}</div>`).join('')
        : `<div class="hr-row one"><b class="hr-side"></b>${row(0)}</div>`);
    this.cells = [...this.map.querySelectorAll('.hr-c')];
    const start = this.cells.find(c => c.dataset.at != null);
    if (start) start.tabIndex = 0; // the map is one stop for the Tab key
  }

  linesHtml() {
    const { data, spot, colors } = this;
    const all = data.legend.reduce((n, l) => n + l.runouts, 0);
    const own = data.legend.filter((_, k) => colors[k] !== REST);
    const rest = data.legend.filter((_, k) => colors[k] === REST);
    const from = 3 - data.streets_left - (spot.actor == null ? 0 : 1);
    const streets = STREETS.map((name, k) => [name, k]).slice(from);
    const share = lines => pct(lines.reduce((n, l) => n + l.runouts, 0) / all);
    // (with nobody to act before the river comes there is no such fold)
    const given = data.streets_left === 1 && spot.actor == null ? '' : '<p>If the other player does not fold before the river:</p>';
    return `${given}<div class="hr-lines" style="--streets:${streets.length}">` +
      `<div class="hr-line head"><i></i>${streets.map(([name]) => `<span>${name}</span>`).join('')}<em>runouts</em></div>` +
      own.map(l => {
        const at = lineStreets(l, spot);
        return `<div class="hr-line" data-line="${data.legend.indexOf(l)}"><i style="background:${colors[data.legend.indexOf(l)]}"></i>` +
          streets.map(([, k]) => `<span>${wordsHtml(at.find(s => s.street === k)?.words || [])}</span>`).join('') + `<em>${share([l])}</em></div>`;
      }).join('') +
      (rest.length ? `<div class="hr-line rest" data-line="rest"><i class="hr-rest" style="background-color:${REST}"></i><span>${rest.length} other line${rest.length > 1 ? 's' : ''}</span><em>${share(rest)}</em></div>` : '') +
      '</div>';
  }

  scaleHtml() {
    if (this.most - this.least < 0.005) return `<div class="hr-scale"><span>${chips(this.most)} more from here on, whatever comes</span></div>`;
    const stops = [0, 0.25, 0.5, 0.75, 1].map(t => heatColor(t, 0, 1)).join(', ');
    return `<div class="hr-scale"><b>${chips(this.least)}</b><i style="background:linear-gradient(90deg, ${stops})"></i><b>${chips(this.most)}</b>` +
      '<span>more from here on, on average</span></div>';
  }

  // ----- one runout -----

  colorAt(at) {
    const { line_idx: lines, added_put_in: added } = this.data;
    return this.show === 'line' ? this.colors[lines[at]] : heatColor(added[at], this.least, this.most);
  }

  /** The cards of a cell: turn and river, or the river alone. */
  cardsAt(at) {
    const { cards, streets_left: left } = this.data, n = cards.length;
    return left === 2 ? [cards[Math.floor(at / n)], cards[at % n]] : [cards[at]];
  }

  /** What a cell says, as plain words and laid out. */
  tipAt(at) {
    const { data, spot } = this, line = data.legend[data.line_idx[at]], cards = this.cardsAt(at);
    const names = cards.length === 2 ? ['Turn', 'River'] : ['River'];
    const streets = lineStreets(line, spot);
    const facts = [
      ['This exact line', pct(data.line_prob[at])],
      ['Gets to the river', pct(data.river_prob[at])],
      ['Puts in from here on', chips(data.added_put_in[at])],
      ['Has put in by the end', chips(data.put_in[at])],
    ];
    const text = [cards.map((c, k) => `${names[k]} ${c}`).join(', '),
      ...streets.map(s => `${STREETS[s.street]}: ${s.words.map(w => w.text).join(' · ')}`),
      ...facts.map(([what, x]) => `${what}: ${x}`)].join('\n');
    const rows = list => `<div>${list.map(([what, say]) => `<span>${what}</span>${say}`).join('')}</div>`;
    const html = `<div class="hr-tip"><b><i style="background:${this.colorAt(at)}"></i>${cards.map((c, k) => `${names[k]} ${card(c)}`).join(', ')}</b>` +
      rows(streets.map(s => [STREETS[s.street], `<p>${wordsHtml(s.words)}</p>`])) + rows(facts.map(([what, x]) => [what, `<em>${x}</em>`])) + '</div>';
    return { text, html };
  }

  /** Hangs what a cell says on `el` as the page's tip: on the map under the
   *  mouse, where the tip follows the pointer from cell to cell, or on the
   *  cell itself for the keys. */
  hang(el, at) {
    if (this.tip && this.tip.el !== el) this.unhang();
    this.tip = { el, at };
    const { text, html } = this.tipAt(at);
    el.dataset.tipHtml = html;
    el.dataset.tip = text;
    if (el !== this.map) {
      el.setAttribute('role', 'button');
      el.setAttribute('aria-label', text);
    }
    this.light(at);
  }

  unhang() {
    for (const a of ['data-tip', 'data-tip-html']) this.tip?.el.removeAttribute(a);
    this.tip = null;
    this.light(null);
  }

  /** The same beside a cell a finger has tapped, in the panel itself: the page
   *  places its tips by the window, and on a phone Browse is wider than that. */
  tell(at) {
    if (at != null) this.unhang();
    this.tapped = at;
    this.card.innerHTML = at == null ? '' : `${this.tipAt(at).html}<p>tap it again to go there</p>`;
    this.light(at);
    if (at == null) return;
    const box = this.el.getBoundingClientRect(), cell = this.cells[at].getBoundingClientRect(), seen = window.visualViewport;
    const { offsetWidth: w, offsetHeight: h } = this.card;
    const low = seen && cell.top - seen.offsetTop > seen.height / 2;
    this.card.style.left = `${Math.max(0, Math.min(cell.left + cell.width / 2 - box.left - w / 2, box.width - w))}px`;
    this.card.style.top = `${low ? cell.top - box.top - h - 8 : cell.bottom - box.top + 8}px`;
  }

  /** Nothing is pointed at any more. */
  letGo() {
    this.unhang();
    this.tell(null);
    this.only(null);
  }

  /** Marks the turn and the river of the cell pointed at on the map's sides. */
  light(at) {
    for (const el of this.lit || []) el.classList.remove('on');
    this.lit = [];
    if (at == null || !this.data) return;
    const n = this.data.cards.length, rows = [...this.map.children];
    this.lit = [rows[0].children[at % n + 1], this.data.streets_left === 2 && rows[Math.floor(at / n) + 1].children[0]].filter(Boolean);
    for (const el of this.lit) el.classList.add('on');
  }

  /** Only the runouts of one line, while the pointer is on it in the key. */
  only(line) {
    if (this.onlyLine === line) return;
    this.onlyLine = line;
    this.cells?.forEach((cell, at) => {
      const k = this.data?.line_idx[at];
      cell.classList.toggle('off', line != null && k != null && (line === 'rest' ? this.colors[k] !== REST : k !== +line));
    });
  }

  onOver(e) {
    if (this.touch || this.old || !this.data) return;
    this.only(e.target.closest('.hr-line[data-line]')?.dataset.line ?? null);
    const at = e.target.closest('.hr-c[data-at]')?.dataset.at;
    if (at != null) this.hang(this.map, +at);
    else if (this.tip?.el === this.map) this.unhang();
  }

  /** The keys have come to a cell (not a press of the mouse, which is over it). */
  onFocus(e) {
    const at = e.target.closest('.hr-c[data-at]')?.dataset.at;
    if (at != null && this.tip?.el !== this.map && this.data && !this.old) this.hang(e.target, +at);
  }

  onClick(e) {
    if (!this.spot) return;
    const on = sel => e.target.closest(sel);
    const combo = on('[data-combo]')?.dataset.combo, show = on('[data-show]')?.dataset.show, cell = on('.hr-c[data-at]');
    if (combo) {
      this.picked = combo;
      this.render(this.el.parentElement, { ...this.spot });
    } else if (show && show !== this.show) {
      this.show = show;
      this.tell(null);
      this.paintTop();
      if (this.data && !this.old) this.paint();
    } else if (on('[data-again]')) {
      this.load();
    } else if (cell && this.data && !this.old) {
      const at = +cell.dataset.at;
      // a finger has no hover: the first tap tells, the second one goes
      if (this.touch && this.tapped !== at) this.tell(at);
      else this.open(at);
    } else this.tell(null);
  }

  onKey(e) {
    const cell = e.target.closest('.hr-c[data-at]');
    if (!cell || !this.data || this.old) return;
    const move = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      this.open(+cell.dataset.at);
    } else if (move) {
      e.preventDefault();
      const next = this.cells[this.step(+cell.dataset.at, ...move)];
      cell.tabIndex = -1;
      next.tabIndex = 0;
      this.unhang();
      next.focus();
    }
  }

  /** The next runout that way, past the empty cells; the same one at the edge. */
  step(at, down, right) {
    const { line_idx: lines, cards } = this.data, n = cards.length;
    for (let t = Math.floor(at / n) + down, r = at % n + right; t >= 0 && r >= 0 && r < n && t * n < lines.length; t += down, r += right) {
      if (lines[t * n + r] != null) return t * n + r;
    }
    return at;
  }

  open(at) {
    this.picked = this.combo; // it stays the one looked at when Browse has moved
    this.go(runoutPath(this.data.legend[this.data.line_idx[at]], this.spot, this.cardsAt(at)));
  }
}
