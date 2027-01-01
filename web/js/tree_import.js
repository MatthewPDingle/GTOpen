// SETUP's way in for another solver's tree: a window to paste one or to open its
// .txt file, and a line under the ranges whose link has in its tip what
// GTOpen does otherwise (the owner wants such notes behind a link, not in a box).
// Reading the tree is tree_text.js.
import { readTreeText, treeLine } from './tree_text.js';

/** `apply(spot)` puts a spot into SETUP; `parseRange(text)` rejects a range
 *  the server cannot read; `panel` is where the notes go; `toast(text)` says
 *  that it worked. */
export function treeImport({ apply, parseRange, panel, toast }) {
  const dialog = document.createElement('dialog');
  dialog.className = 'import-dialog';
  dialog.setAttribute('aria-labelledby', 'tree-title');
  dialog.innerHTML = `
    <h2 id="tree-title">Open a tree from another solver</h2>
    <p id="tree-help">Some solvers can copy a tree’s settings as text, in lines like #Range0#AA,KK and #Pot#40. Paste them here, or open the .txt file they were saved in. Ranges, board, pot, stacks, rake and bet sizes go into Setup.</p>
    <textarea aria-label="Tree as text" aria-describedby="tree-help tree-error" spellcheck="false" autofocus placeholder="#Range0#AA,KK,AKs…&#10;#Range1#QQ,JJ,AQs…&#10;#Board#Qs Jh 2h&#10;#Pot#40&#10;…"></textarea>
    <p id="tree-error" class="bs-error" role="alert" hidden></p>
    <div class="btn-row">
      <button type="button" class="btn ghost" data-do="file">OPEN A FILE…</button>
      <button type="button" class="btn ghost" data-do="cancel">CANCEL</button>
      <button type="button" class="btn primary" data-do="open">OPEN TREE</button>
    </div>
    <input type="file" accept=".txt,text/plain" hidden>`;
  document.body.appendChild(dialog);
  const box = dialog.querySelector('textarea');
  const file = dialog.querySelector('input');
  const error = dialog.querySelector('#tree-error');
  const on = (name, run) => dialog.querySelector(`[data-do="${name}"]`).addEventListener('click', run);

  // the tree is for two players, and so are its notes
  const notes = document.createElement('div');
  notes.className = 'tree-notes only-2';
  notes.hidden = true;
  panel.appendChild(notes);

  function complain(text) {
    error.textContent = text;
    error.hidden = !text;
    box.setAttribute('aria-invalid', String(!!text));
  }

  /** Read a tree and put it into SETUP; false with the reason in the window
   *  when that does not work. */
  async function take(text) {
    let read;
    try {
      read = readTreeText(text);
      // both ranges before anything in SETUP changes: half a tree there would
      // pass for the whole one
      for (const [range, who] of [[read.spot.range_oop, 'out of position'], [read.spot.range_ip, 'in position']]) {
        await parseRange(range).catch(e => {
          // only a refusal is about the range: with no answer the tree is fine
          throw e.status === 400 ? new Error(`The range of the player ${who} could not be read: ${e.detail}`) : e;
        });
      }
      await apply(read.spot);
    } catch (e) {
      show(text);
      complain(e.message);
      return false;
    }
    dialog.close();
    const line = treeLine(read.spot), more = read.notes.length;
    const head = document.createElement('p');
    head.append(`From the tree you opened: ${line}`);
    if (more) {
      const link = document.createElement('button');
      link.type = 'button';
      link.className = 'model-evidence-link';
      link.textContent = more === 1 ? '1 difference' : `${more} differences`;
      link.dataset.tip = `Not the same as in the solver it came from:\n${read.notes.map(note => `\u2022 ${note}`).join('\n')}`;
      link.setAttribute('data-tip-click', '');
      head.append(' \u00b7 ', link);
    }
    // the one note that asks for something stays in sight
    const todo = document.createElement('p');
    todo.className = 'tree-missing';
    todo.textContent = read.missing;
    notes.replaceChildren(head, ...(read.missing ? [todo] : []));
    notes.hidden = false;
    toast(`Tree opened: ${line}`);
    return true;
  }

  function show(text = '') {
    box.value = text;
    complain('');
    if (!dialog.open) dialog.showModal();
    box.focus();
  }

  box.addEventListener('input', () => complain(''));
  on('open', () => (box.value.trim() ? take(box.value) : complain('Paste a tree first.')));
  on('cancel', () => dialog.close());
  on('file', () => file.click());
  file.addEventListener('change', async () => {
    const picked = file.files[0];
    file.value = '';
    if (!picked) return;
    // a script with a tree in it is a few megabytes at most
    if (picked.size > 50e6) return complain('That file is too large to be a tree.');
    const text = await picked.text().catch(() => null);
    if (text == null) complain('That file could not be read.');
    else await take(text);
  });

  return { show: () => show(), take, hideNotes: () => { notes.hidden = true; } };
}
