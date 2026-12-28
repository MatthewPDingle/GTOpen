// A refinement belongs to the open solve. Moving the Browse cursor never
// moves the job or its Undo. Replacing the solve retires all pending replies.
import { api } from './api.js';

const show = (el, yes) => el.classList.toggle('hidden', !yes);
const pct = n => !Number.isFinite(n) ? '…' : n > 0 && n < 0.0001 ? '<0.0001%'
  : Number(n.toFixed(4)) + '%';
const samePath = (a, b) => a?.length === b?.length &&
  a.every((s, i) => s.type === b[i].type && s.index === b[i].index && s.card === b[i].card);

export class Subgame {
  constructor(host, onChange) {
    this.host = host;
    this.onChange = onChange;
    const find = sel => host.querySelector(sel);
    this.toggle = find('.sg-toggle');
    this.body = find('#sg-body');
    this.form = find('.sg-form');
    this.target = find('[name="target"]');
    this.rounds = find('[name="rounds"]');
    this.go = find('.sg-go');
    this.stop = find('.sg-stop');
    this.undo = find('.sg-undo');
    this.summary = find('.sg-summary');
    this.hint = find('.sg-hint');
    this.result = find('.sg-result');
    this.error = find('.sg-error');
    this.epoch = 0;
    this.reset();
    this.toggle.addEventListener('click', () => {
      this.open = !this.open;
      this.paint();
      if (this.open && !this.running) this.request('read');
    });
    this.form.addEventListener('submit', event => {
      event.preventDefault();
      if (!this.eligible || this.running || this.pending) return;
      const target = Number(this.target.value), rounds = Number(this.rounds.value);
      if (!this.target.value || !Number.isFinite(target) || target < 0 ||
          !Number.isInteger(rounds) || rounds < 1 || rounds > 4294967295) {
        this.error.textContent = 'Enter a non-negative target and a whole number of iterations.';
        return;
      }
      this.request('solve', { path: this.path.slice(), target_exploit_pct: target, max_iterations: rounds, engine: 'auto' });
    });
    this.stop.addEventListener('click', () => this.request('stop'));
    this.undo.addEventListener('click', () => this.request('undo'));
  }

  reset() {
    this.epoch++;
    clearTimeout(this.timer);
    this.info = null;
    this.available = this.eligible = this.pending = this.open = this.reading = false;
    this.path = [];
    this.error.textContent = '';
    this.paint();
  }

  // Drop a retired result or undo (e.g. after a trust edit) while keeping the current node.
  clear() {
    this.epoch++;
    clearTimeout(this.timer);
    this.info = null;
    this.pending = this.open = this.reading = false;
    this.error.textContent = '';
    this.paint();
  }

  get running() { return this.info?.state === 'running'; }

  // A stale node must never start work while its successor is loading.
  loading() {
    this.eligible = false;
    this.paint();
  }

  node(view, path, level, spot) {
    if (!(level >= 59) || view?.players?.length !== 2) {
      this.reset();
      return;
    }
    const allIn = view.node_type === 'chance' &&
      view.pot >= spot?.starting_pot + 2 * spot?.effective_stack - 1e-8;
    this.available = true;
    if (!samePath(this.path, path)) this.error.textContent = '';
    this.path = path.slice();
    this.eligible = path.length > 0 && !allIn && ['action', 'chance'].includes(view.node_type);
    this.paint();
    if (!this.mainRunning && !this.running && !this.pending && !this.reading) this.request('read');
  }

  main(st) {
    this.mainRunning = st.state === 'running';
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
      if (this.running || kind === 'solve' || info.error) this.open = true;
      if (info.error) this.error.textContent = info.error;
      changed = kind === 'undo' || (wasRunning || kind === 'solve') && info.applied && !this.running;
      notify = changed || this.running !== wasRunning;
    } catch (e) {
      if (id !== this.epoch) return;
      this.error.textContent = e.message;
      if (kind !== 'read') this.open = true;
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
    const s = this.info, running = this.running, undo = !!s?.can_undo && !running;
    show(this.host, this.available && !this.mainRunning && (this.eligible || running || undo || this.pending));
    this.toggle.textContent = this.eligible ? 'Solve further' : running ? 'Refining line' : 'Last refinement';
    this.toggle.setAttribute('aria-expanded', String(this.open));
    show(this.body, this.open);
    // The full line below already includes the percentages while expanded.
    show(this.summary, !this.open);
    show(this.form, this.eligible && !running);
    show(this.hint, this.eligible && !running);
    show(this.stop, running);
    show(this.undo, undo);
    this.go.disabled = this.pending || !this.eligible || running || !!this.mainRunning;
    this.stop.disabled = this.undo.disabled = this.pending;
    this.stop.textContent = running && this.pending ? 'Stopping…' : 'Stop';
    this.undo.title = undo ? 'Restore ' + s.undo_label : '';
    this.summary.textContent = '';
    this.result.textContent = '';
    if (!s || s.state === 'idle') return;
    const here = samePath(s.path, this.path);
    const title = here ? 'This node' : s.label;
    const previous = undo && !s.applied ? ' Undo restores ' + s.undo_label + '.' : '';
    if (s.before_pct == null) {
      this.summary.textContent = running ? 'Preparing…' : 'Stopped';
      this.result.textContent = running ? 'Measuring ' + (here ? 'this node' : title) + '…' : 'Stopped. No change.' + previous;
      return;
    }
    const twins = s.suit_twins ? ' + ' + s.suit_twins + ' suit equivalent' + (s.suit_twins > 1 ? 's' : '') : '';
    const delta = pct(s.before_pct) + ' → ' + pct(s.subtree_exploit_pct);
    const rounds = 'iter ' + s.iteration + ' / ' + s.max_iterations;
    const time = s.elapsed_secs < 1 ? Math.round(s.elapsed_secs * 1000) + ' ms' : s.elapsed_secs.toFixed(2) + ' s';
    let note = '';
    if (s.state === 'stopped') note = 'Stopped. No change.';
    else if (!running && !s.applied) note = s.iteration === 0 ? 'Already at target.' : 'No improvement. No change.';
    else if (!running && s.subtree_exploit_pct > s.target_exploit_pct) note = 'Target not reached.';
    this.summary.textContent = running ? 'iter ' + s.iteration + ' · ' + pct(s.subtree_exploit_pct)
      : s.state === 'stopped' ? 'Stopped' : here ? delta : 'Last line';
    this.result.textContent = [title + twins, delta + ' of node pot', rounds, s.engine.toUpperCase(), time, note]
      .filter(Boolean).join(' · ') + previous;
  }
}
