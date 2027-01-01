// The Preflop Lab's window for a folder of ranges. Nothing on the page
// changes until OPEN RANGES, even when a second folder replaces the first.
import { droppedRanges, readRangeFolder } from './range_folder.js';

const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

export function rangeFolder({ parseRange, apply }) {
  const dialog = document.createElement('dialog');
  dialog.className = 'import-dialog range-folder';
  dialog.setAttribute('aria-labelledby', 'range-folder-title');
  dialog.innerHTML = `
    <h2 id="range-folder-title">Open a PioSOLVER range folder</h2>
    <p>Choose the top folder of your ranges or drop it here. Each action has its own .txt file, named by the line of play, like <b>BB_vs_BTN_call.txt</b> or <b>BTN_2.5bb_BB_Call.txt</b>.</p>
    <div role="status"></div>
    <div class="range-files"></div>
    <p class="bs-error" role="alert" hidden></p>
    <div class="btn-row">
      <button type="button" class="btn ghost" data-do="file" autofocus data-tip="Pick the folder that holds all your range files. Folders inside it are read too.">CHOOSE FOLDER…</button>
      <button type="button" class="btn ghost" data-do="cancel" data-tip="Closes this window. The charts you had open stay.">CANCEL</button>
      <button type="button" class="btn primary" data-do="open" disabled data-tip="Shows these ranges in the Preflop Lab. Your solve stays as it is, and you can switch back to it at any time.">OPEN RANGES</button>
    </div>
    <input type="file" webkitdirectory multiple hidden>`;
  document.body.appendChild(dialog);
  const box = dialog.querySelector('.range-files');
  const status = dialog.querySelector('[role="status"]');
  const error = dialog.querySelector('[role="alert"]');
  const input = dialog.querySelector('input');
  const button = name => dialog.querySelector(`[data-do="${name}"]`);
  const open = button('open');
  let reading, preview;

  function reset() {
    reading?.abort();
    preview = null;
    open.disabled = true;
    status.textContent = '';
    box.replaceChildren();
    error.hidden = true;
  }

  function list(title, files, expanded) {
    if (!files.length) return;
    const details = document.createElement('details');
    details.open = expanded;
    const summary = document.createElement('summary');
    summary.textContent = title;
    const ul = document.createElement('ul');
    for (const row of files) {
      const li = document.createElement('li');
      const note = document.createElement('span');
      note.className = 'dim';
      if (row.reason) note.textContent = row.reason;
      else {
        const hands = row.combos < .01 ? '<0.01 combos' : count(+row.combos.toFixed(2), 'combo');
        note.textContent = `${row.label} · ${hands}${row.partial ? ' · part of the range' : ''}`;
      }
      li.append(row.path, note);
      ul.append(li);
    }
    details.append(summary, ul);
    box.append(details);
  }

  async function read(files, drop) {
    reset();
    reading = new AbortController();
    const { signal } = reading;
    status.textContent = 'Reading the folder…';
    const progress = (i, n) => { status.textContent = `Reading range ${i} of ${n}…`; };
    try {
      const picked = drop ? await droppedRanges(drop, signal) : files;
      const result = await readRangeFolder(picked, parseRange, { signal, progress });
      if (signal.aborted || !dialog.open) return;
      const { name, midHand, charts, accepted, repeats, skipped } = result;
      status.textContent = `${name} · ${count(accepted.length, 'range')} at ${count(charts.length, 'decision')}${repeats.length ? ` · ${count(repeats.length, 'repeat')}` : ''} · ${skipped.length} skipped`;
      if (midHand) {
        const hint = document.createElement('p');
        hint.className = 'warn';
        hint.textContent = `“${name}” looks like part of a hand. If it sits inside a bigger folder, pick that one, so GTOpen can see what happened before.`;
        box.append(hint);
      }
      list('Ranges found', accepted, true);
      list('Files that repeat a range', repeats, false);
      list('Files skipped and why', skipped, !accepted.length);
      if (!charts.length) throw new Error('No ranges to open. Check the file names and the hands in each file.');
      const note = document.createElement('p');
      note.textContent = 'The chart averages suits. Copy range keeps the individual combos. Unlisted hands fold, or check for free. The folder stays in this tab until you reload.';
      box.append(note);
      if (charts.some(c => c.partial)) {
        const partial = document.createElement('p');
        partial.textContent = 'For decisions marked “part of the range”, you’ll see only the hands in the files. You can copy those hands, but a player model needs a complete chart.';
        box.append(partial);
      }
      preview = result;
      open.disabled = false;
    } catch (e) {
      if (signal.aborted || !dialog.open) return;
      if (!box.children.length) status.textContent = '';
      error.textContent = e.status === 0 ? 'Could not reach GTOpen. Check that it is running and choose the folder again.' : e.message;
      error.hidden = false;
    }
  }

  button('file').addEventListener('click', () => input.click());
  input.addEventListener('change', () => {
    const done = read(input.files);
    input.value = ''; // the same folder can be picked again
    return done;
  });
  dialog.addEventListener('dragover', e => e.preventDefault());
  dialog.addEventListener('drop', e => {
    e.preventDefault();
    return read(null, e.dataTransfer);
  });
  button('cancel').addEventListener('click', () => dialog.close());
  dialog.addEventListener('close', () => { if (!dialog.open) reset(); });
  open.addEventListener('click', () => {
    if (!preview || !dialog.open) return;
    apply(preview);
    dialog.close();
  });
  return () => { reset(); dialog.showModal(); };
}
