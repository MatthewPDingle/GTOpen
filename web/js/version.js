// The app's version in the header: a quiet link to the change log.
//
// The server reads the version and release date from the newest entry of
// CHANGELOG.md (GET /api/version), so the link shows what the checkout holds
// at this page load. Against an older server, or outside a checkout, the link
// keeps its plain "change log" text.
//
// The installed app (crates/desktop) says so in the same reply (`installed`:
// the system it runs on). A weekly release brings its page and server together,
// so there the note is the other way round: a newer release is out.

// The page and the change log come from disk, so a pull alone updates them.
// The server program does not change until it is rebuilt and restarted. It
// reports what it can do as a number (`server_level`, SERVER_LEVEL in
// crates/server/src/version.rs); when that is below what this page needs,
// the header asks for a restart. Raise both together whenever the page
// starts to need something new from the server.
export const NEEDS_SERVER_LEVEL = 86;

export const RESTART_LABEL = '\u26a0 restart GTOpen';
export const RESTART_TIP = 'This page is newer than the GTOpen program that is running, so some things will be missing or wrong. ' +
  'Save your work, close GTOpen, start it again (it rebuilds itself, which takes a few minutes), then refresh this page.';

/** True when the running server is older than this page needs (no reply = older still). */
export function needsRestart(info) {
  return !((info?.server_level ?? 0) >= NEEDS_SERVER_LEVEL);
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** '2026-11-18' as '18 Nov 2026'; '' for anything else. */
export function releaseDate(iso) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso || '');
  if (!m || +m[2] < 1 || +m[2] > 12) return '';
  return `${+m[3]} ${MONTHS[+m[2] - 1]} ${m[1]}`;
}

/** The link's text: 'v1.0.0 · 18 Nov 2026'. */
export function versionLabel(info) {
  if (!info?.version) return 'change log';
  const date = releaseDate(info.date);
  return date ? `v${info.version} · ${date}` : `v${info.version}`;
}

/** The installed app on each system: its icon, its installer and how that one is used. */
const INSTALLED = {
  windows: { icon: 'beside the clock (it can be behind the small arrow there)', file: 'GTOpen-Setup.exe', next: 'quit GTOpen and open the file you downloaded' },
  macos: { icon: 'in the Dock', file: 'GTOpen.dmg', next: 'quit GTOpen, open the file you downloaded and drag GTOpen to Applications again' },
};
const LATEST_RELEASE = 'https://api.github.com/repos/MatthewPDingle/GTOpen/releases/latest';

/** The link's tooltip. */
export function versionTip(info) {
  const open = 'Click to see what changed in each version (opens the change log on GitHub).';
  if (!info?.version) return open;
  const date = releaseDate(info.date);
  const commit = info.commit ? ` (commit ${info.commit})` : '';
  const app = INSTALLED[info.installed];
  return `GTOpen ${info.version}${date ? `, released ${date}` : ''}${commit}.\n` + (app
    ? `Click to see what is new in it.\nGTOpen goes on running when you close this page. To quit it, right-click its icon ${app.icon}.`
    : open);
}

function newer(a, b) {
  const [x, y] = [a, b].map(v => v.split('.').map(Number));
  const at = x.findIndex((n, i) => n !== y[i]);
  return at >= 0 && x[at] > y[at];
}

/** The installed app's note about a newer weekly release: {text, tip, href}, or null.
 *  `release` is GitHub's reply about the latest one. */
export function updateNote(info, release) {
  const app = INSTALLED[info?.installed];
  const version = /^v(\d+\.\d+\.\d+)$/.exec(release?.tag_name || '')?.[1];
  if (!app || !version || !info.version || !newer(version, info.version)) return null;
  const href = release.assets?.find(a => a.name === app.file)?.browser_download_url || '';
  if (!href.startsWith('https://github.com/')) return null;
  return {
    text: `\u2193 ${version} is out`,
    tip: `A newer GTOpen is out. Click to download it. Then save your work, ${app.next}. Your saves stay as they are.`,
    href,
  };
}

/** Fills the header's note when a newer release is out. No answer, no note. */
export async function initUpdate(notice, info, ask = () => fetch(LATEST_RELEASE).then(r => r.json())) {
  if (!notice || !INSTALLED[info?.installed]) return;
  const note = updateNote(info, await ask().catch(() => null));
  if (!note) return;
  const link = notice.ownerDocument.createElement('a');
  link.textContent = note.text;
  link.href = note.href;
  notice.replaceChildren(link);
  notice.dataset.tip = note.tip;
  notice.classList.remove('hidden');
}

/** `notice` is the header's restart note: shown only when the server is older than the page. */
export async function initVersion(link, fetchInfo, notice = null) {
  if (!link) return;
  let info = null;
  try { info = await fetchInfo(); } catch { /* an older server has no /api/version */ }
  if (notice) {
    const stale = needsRestart(info);
    notice.textContent = stale ? RESTART_LABEL : '';
    if (stale) notice.dataset.tip = RESTART_TIP;
    notice.classList.toggle('hidden', !stale);
  }
  const label = versionLabel(info), at = label.indexOf(' · ');
  link.textContent = label;
  if (at > 0 && link.ownerDocument) {
    // the date in a part of its own: it goes when the bar runs out of room (app.css)
    const when = link.ownerDocument.createElement('span');
    when.className = 'when';
    when.textContent = label.slice(at);
    link.textContent = label.slice(0, at);
    link.append(when);
  }
  link.dataset.tip = versionTip(info);
  if (/^https:\/\//.test(info?.changelog_url || '')) link.href = info.changelog_url;
}

/** Features that cannot be sent to this server without changing the game. */
export function unsupportedPreflopFeatures(info, { sizing, bbAnte, splash, threeBetRake, sideGame, sevenDeuce, coldCalls, limpSeats }) {
  const level = info?.server_level ?? 0;
  return [
    sizing && level < 8 ? 'the new raise sizes' : null,
    bbAnte && level < 8 ? 'a big blind ante' : null,
    splash && level < 12 ? 'a splash pot' : null,
    threeBetRake && level < 21 ? 'GG Network rake' : null,
    sideGame && level < 42 ? 'a side game' : sevenDeuce && level < 45 ? 'the seven-deuce game' : null,
    coldCalls && level < 79 ? 'the cold call setting' : null,
    limpSeats && level < 82 ? 'limps for some seats only' : null,
  ].filter(Boolean);
}
