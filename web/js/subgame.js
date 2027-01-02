// A refinement belongs to the open solve. Moving the Browse cursor never
// moves the job or its Undo. Replacing the solve retires all pending replies.
//
// A solve works on a line as often as it is played, so a rare one can be rough
// in a good solve. After a short rest the row says how far off the play on
// screen is, and marks a line whose hands are only leftovers. (From pull
// request 541 by gag0712.)
import { api } from './api.js';
import { neverSolved } from './live_solve.js';

const show = (el, yes) => el.classList.toggle('hidden', !yes);
const pct = n => !Number.isFinite(n) ? '…' : n > 0 && n < 0.01 ? 'under 0.01%' : n.toFixed(2) + '%';
/** The first server that says how far off a line is before it is solved further. */
export const LOOK_LEVEL = 75;
/** Rest at a point this long before that is asked (ms). */
const REST = 700;
/** Setup's accuracy for a quick look and for study, % of the pot. */
const ROUGH = 0.5, FINE = 0.3;
export const OFF_TIP = 'What a player could still gain from here on by playing perfectly against the other, in % of the pot here. ' +
  `Over ${ROUGH}% the play here is rough, up to ${FINE}% it is fine. A line that is hardly ever played can be rough in a good solve. SOLVE brings it to about 0.05%.`;
const samePath = (a, b) => a?.length === b?.length &&
  a.every((s, i) => s.type === b[i].type && s.index === b[i].index && s.card === b[i].card);
const key = (state, path) => state + JSON.stringify(path);
/** It ended before its first round: the play is as accurate as it aims for. */
const accurate = s => s.state === 'done' && !s.error && !s.applied && s.iteration === 0;

export class Subgame {
  constructor(host, onChange) {
    this.host = host;
    this.onChange = onChange;
    const find = sel => host.querySelector(sel);
    this.go = find('.sg-go');
    this.stop = find('.sg-stop');
    this.undo = find('.sg-undo');
    this.summary = find('.sg-summary');
    this.hands = find('.sg-hands');
    this.error = find('.sg-error');
    this.epoch = this.undoTo = 0;
    this.seen = new Map(); // what was said of a point, by how the solve stood and its path
    this.reset();
    // how accurate, how many rounds and where it runs is the server's to choose
    this.go.addEventListener('click', () => {
      if (!this.go.disabled && !this.running && !this.pending) this.request('solve', { path: this.path.slice() });
    });
    this.stop.addEventListener('click', () => this.request('stop'));
    this.undo.addEventListener('click', () => this.request('undo'));
  }

  reset() {
    this.epoch++;
    clearTimeout(this.timer);
    this.info = null;
    this.lines = [];
    this.available = this.eligible = this.pending = this.reading = false;
    this.path = [];
    this.at = '';
    this.seen.clear();
    this.error.textContent = '';
    this.paint();
  }

  // Drop a retired result or undo (e.g. after a trust edit) while keeping the current node.
  clear() {
    this.epoch++;
    clearTimeout(this.timer);
    this.info = null;
    this.lines = [];
    this.pending = this.reading = false;
    this.error.textContent = '';
    this.paint();
  }

  get running() { return this.info?.state === 'running'; }

  /** Was the play at `path` solved further since the last lock change, or found
   *  accurate as it is? A lock change resets this object, so every line it
   *  knows is newer than the locks. */
  covers(path) {
    return this.lines.some(line => samePath(line, path.slice(0, line.length)));
  }

  /** Rest here, then ask how far off the play is. A step away hangs up. */
  rest() {
    const at = this.eligible && !this.mainRunning && !this.running && !this.pending && !this.unsolved && !this.seen.has(this.at) ? this.at : '';
    if (at === (this.asked || '')) return;
    this.asked = at;
    clearTimeout(this.restTimer);
    this.looking?.abort();
    if (!at) return;
    const { path } = this, one = this.looking = new AbortController();
    this.restTimer = setTimeout(async () => {
      const said = await api.subgameLook(path, one.signal).catch(() => null); // SOLVE says why not
      if (this.asked !== at) return;
      // (other work runs, or the solve is another one by now: asked again when it is read again)
      if (said?.pct == null || at !== key(said.state, path)) return;
      this.seen.set(at, said);
      this.asked = '';
      this.paint();
    }, REST);
  }

  /** Browse shows something else than the open solve. The job, its UNDO and the
   *  lines it knows stay for when the solve is back. */
  hide() {
    this.available = this.eligible = false;
    this.paint();
  }

  // A stale node must never start work while its successor is loading.
  loading() {
    this.eligible = false;
    this.paint();
  }

  node(view, path, level, spot) {
    if (!(level >= 66) || view?.players?.length !== 2) {
      this.reset();
      return;
    }
    const allIn = view.node_type === 'chance' &&
      view.pot >= spot?.starting_pot + 2 * spot?.effective_stack - 1e-8;
    this.available = true;
    if (!samePath(this.path, path)) this.error.textContent = '';
    this.path = path.slice();
    this.at = level >= LOOK_LEVEL && view.state ? key(view.state, path) : '';
    this.eligible = path.length > 0 && !allIn && ['action', 'chance'].includes(view.node_type);
    this.paint();
    if (!this.mainRunning && !this.running && !this.pending && !this.reading) this.request('read');
  }

  main(st) {
    this.mainRunning = st.state === 'running';
    this.unsolved = neverSolved(st); // no play leads here yet that is worth solving on from
    if (this.mainRunning) {
      this.clear();
      return;
    }
    if (this.available && !this.pending && !this.reading && st.refining && !this.running) this.request('read');
    this.paint();
  }

  async request(kind, opts) {
    if (this.pending || !this.available || this.mainRunning) return;
    const id = ++this.epoch;
    clearTimeout(this.timer);
    const wasRunning = this.running;
    this.pending = kind !== 'read';
    this.reading = !this.pending;
    this.error.textContent = '';
    this.paint();
    let changed = false, notify = false;
    try {
      const info = await (kind === 'solve' ? api.subgameSolve(opts)
        : kind === 'stop' ? api.subgameStop() : kind === 'undo' ? api.subgameUndo() : api.subgameStatus());
      if (id !== this.epoch) return;
      this.info = info;
      if (info.error) this.error.textContent = info.error;
      const ended = (wasRunning || kind === 'solve') && !this.running;
      changed = kind === 'undo' || ended && info.applied;
      // UNDO takes the last change back, and all that was measured after it
      if (kind === 'undo') this.lines.length = Math.min(this.lines.length, this.undoTo);
      else if (changed) this.undoTo = this.lines.push(info.path) - 1;
      else if (ended && accurate(info)) this.lines.push(info.path);
      // solved further before this page was opened: the server forgets it with the next lock change
      const found = kind === 'read' && !ended && info.applied && !this.covers(info.path);
      if (found) this.undoTo = this.lines.push(info.path) - 1;
      notify = changed || found || this.running !== wasRunning;
    } catch (e) {
      if (id !== this.epoch) return;
      this.error.textContent = e.message;
      // A refused start can also mean another tab is already refining.
      if (kind !== 'read' && (e.status === 409 || !e.status)) {
        this.timer = setTimeout(() => this.request('read'), 1000);
      }
    } finally {
      if (id === this.epoch) {
        this.pending = this.reading = false;
        this.paint();
        if (this.running) {
          clearTimeout(this.timer);
          // A river can finish while the launch reply is still in flight.
          const delay = this.error.textContent ? 1000 : kind === 'solve' ? 0 : 150;
          this.timer = setTimeout(() => this.request('read'), delay);
        }
        if (notify) this.onChange(changed);
      }
    }
  }

  paint() {
    const s = this.info, running = this.running, undo = !!s?.can_undo && !running, can = this.eligible && !this.unsolved;
    show(this.host, this.available && !this.mainRunning && (can || running || undo || this.pending));
    show(this.go, can && !running);
    show(this.stop, running);
    show(this.undo, undo);
    this.go.disabled = this.pending || !can || running || !!this.mainRunning;
    this.stop.disabled = this.undo.disabled = this.pending;
    this.stop.textContent = running && this.pending ? 'STOPPING…' : 'STOP';
    this.undo.dataset.tip = undo ? 'Puts back the play from before this was solved further: ' + s.undo_label : '';
    const seen = can && !running && this.seen.get(this.at), says = this.say(s, running, undo, seen);
    this.summary.textContent = says;
    // the tip is for a figure; the keyboard stops at it for that
    for (const [name, value] of [['data-tip', OFF_TIP], ['tabindex', '0']]) {
      if (/ of the pot/.test(says)) this.summary.setAttribute(name, value); else this.summary.removeAttribute(name);
    }
    show(this.hands, !!seen?.hands);
    this.hands.dataset.tip = seen?.hands || '';
    this.rest();
  }

  /** The one line beside the buttons: about the last line solved further, or how
   *  far off the play on screen is. */
  say(s, running, undo, seen) {
    const off = seen ? (seen.pct > ROUGH ? 'rough: ' : seen.pct <= FINE ? 'fine: ' : '') + `off by ${pct(seen.pct)} of the pot` : '';
    if (!s || s.state === 'idle') return off;
    const here = samePath(s.path, this.path), where = here ? '' : s.label + ': ';
    if (off && !here) return off;
    // a rare line is solved from nothing: no figure until it is better than what is there
    const now = s.subtree_exploit_pct <= s.before_pct ? s.subtree_exploit_pct : NaN;
    if (running) return where + (s.before_pct == null ? 'starting…' : pct(s.before_pct) + ' → ' + pct(now) + ' of the pot');
    // what is left of an older line is only its UNDO
    if (!s.applied && !here) return undo ? 'UNDO puts back ' + s.undo_label : '';
    if (s.state === 'stopped') return 'stopped, nothing changed';
    if (!s.applied) return accurate(s) ? 'already this accurate: ' + pct(s.before_pct) + ' of the pot' : 'no better play found, nothing changed';
    return where + 'off by ' + pct(s.before_pct) + ' of the pot before, ' + pct(s.subtree_exploit_pct) + ' now';
  }
}
