// A GTOpen of its own for random_use.mjs: the server in a new folder with an empty saves/, so that nobody's solves are
// touched, and Chrome with nothing remembered. Both end with the tool.
import { execFileSync, spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, symlinkSync } from 'node:fs';
import { request } from 'node:http';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { needsRestart } from '../web/js/version.js';

export const REPO = resolve(import.meta.dirname, '..');
export const sleep = ms => new Promise(done => setTimeout(done, ms));

const home = mkdtempSync(join(tmpdir(), 'gtopen-tool-'));
const children = [];
process.on('exit', () => {
  for (const child of children) child.kill('SIGKILL');
  rmSync(home, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
});
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, () => process.exit(1));

/** The first free port from `port` on. */
const freePort = port => new Promise((found, failed) => {
  const probe = createServer().once('error', () => freePort(port + 1).then(found, failed));
  probe.listen(port, '127.0.0.1', () => probe.close(() => found(port)));
});

/** Starts a program that has to run until the tool ends. */
function run(program, args, settings) {
  const child = spawn(program, args, { cwd: home, ...settings });
  const ended = why => { console.error(`${program} ended: ${why}`); process.exit(1); };
  child.on('error', ended).on('exit', (code, signal) => ended(signal ?? `code ${code}`));
  children.push(child);
  return child;
}

// ---------------------------------------------------------------- the server

/** A link to one of the repository's files or folders (a copy where the system allows no link). */
function lend(name) {
  try { symlinkSync(join(REPO, name), join(home, name)); } catch { cpSync(join(REPO, name), join(home, name), { recursive: true }); }
}

/** This checkout's own server program, the newer of cargo's and the one GTOpen.cmd builds beside it. When there is none yet it is built, on a Mac for its GPU as in start.sh. */
function builtServer() {
  const target = resolve(REPO, process.env.CARGO_TARGET_DIR || 'target'), name = process.platform === 'win32' ? 'gto-server.exe' : 'gto-server';
  const age = program => statSync(program).mtimeMs;
  const [built] = [target, resolve(REPO, 'target/desktop-runtime')].map(f => join(f, 'release', name)).filter(p => existsSync(p)).sort((a, b) => age(b) - age(a));
  if (built) return built;
  const gpu = process.platform === 'darwin' && process.arch === 'arm64' ? ['--features', 'metal'] : [];
  execFileSync('cargo', ['build', '--release', '-p', 'server', ...gpu], { cwd: REPO, stdio: 'inherit' });
  return join(target, 'release', name);
}

/** Where the server answers, once it runs. */
export let site;
/** Starts the server program at `path` (without one this checkout's own); `heard` gets what it prints. */
export async function startServer(path, heard = text => process.stderr.write(text)) {
  const program = path ? resolve(path) : builtServer();
  for (const name of ['saves', 'cache']) mkdirSync(join(home, name));
  // what users put into cache/ themselves (the ready-made charts) stays out
  for (const name of ['web', 'docs', 'CHANGELOG.md', ...readdirSync(join(REPO, 'cache')).filter(f => f !== 'rangelab').map(f => `cache/${f}`)]) lend(name);
  const port = await freePort(3958);
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('GTOPEN_')));
  // nobody listens on port 9: nothing can leave this computer
  const child = run(program, [], { stdio: ['ignore', 'ignore', 'pipe'], env: { ...env, PORT: String(port), GTOPEN_SHARE_RELAY: 'http://127.0.0.1:9' } });
  child.stderr.setEncoding('utf8').on('data', heard);
  site = `http://127.0.0.1:${port}`;
  let info;
  while (!info) { await sleep(200); info = await api('/api/version').catch(() => null); }
  if (needsRestart(info)) throw new Error('the server program is older than the page: build it again');
  console.log(`GTOpen ${info.version}`);
}

/** Any answer of the server: `{ status, text }`. It waits as long as the answer takes: fetch() would give up after five minutes. */
export const ask = (path, body, method = body ? 'POST' : 'GET') => new Promise((done, failed) => {
  request(site + path, { method, headers: { 'Content-Type': 'application/json' } }, reply => {
    let text = '';
    reply.setEncoding('utf8').on('data', part => { text += part; });
    reply.on('end', () => done({ status: reply.statusCode, text })).on('error', failed);
  }).on('error', failed).end(body && JSON.stringify(body));
});
/** What the server answers when all is well. */
export async function api(path, body) {
  const { status, text } = await ask(path, body);
  if (status !== 200) throw new Error(`${path}: ${status} ${text}`);
  return JSON.parse(text);
}

// ------------------------------------------------------------------ the page

export const errors = [];         // the exceptions nobody caught in the page
export const waiting = new Map(); // the requests the page has no answer to yet, by their id
export let send;                  // one call of Chrome's debugging port
/** Starts Chrome with an empty page. `asked` answers what the page asks in a window (confirm, prompt). */
export async function startChrome(path, scale, asked) {
  const program = path || [
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    'C:/Program Files/Google/Chrome/Application/chrome.exe',
    '/usr/bin/google-chrome', '/usr/bin/chromium', '/usr/bin/chromium-browser',
  ].find(existsSync);
  if (!program) throw new Error('no Google Chrome found: name it with --chrome');
  const port = await freePort(4410);
  run(program, ['--headless=new', `--remote-debugging-port=${port}`, `--user-data-dir=${join(home, 'chrome')}`,
    // a real scale: with an emulated one some of the thin lines between the cells of a grid are lost
    `--force-device-scale-factor=${scale}`, '--no-first-run', '--hide-scrollbars', 'about:blank'], { stdio: 'ignore' });
  let tab;
  while (!tab) {
    await sleep(200);
    const tabs = await fetch(`http://127.0.0.1:${port}/json`).then(r => r.json()).catch(() => []);
    tab = tabs.find(t => t.type === 'page');
  }
  const socket = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise(open => { socket.onopen = open; });
  const calls = new Map();
  let id = 0;
  send = (method, params = {}) => new Promise((done, failed) => {
    calls.set(++id, { done, failed });
    socket.send(JSON.stringify({ id, method, params }));
  });
  socket.onmessage = ({ data }) => {
    const { id, result, error, method, params } = JSON.parse(data);
    if (method === 'Runtime.exceptionThrown') errors.push(params.exceptionDetails.exception?.description || params.exceptionDetails.text);
    if (method === 'Page.javascriptDialogOpening') asked(params);
    if (method === 'Page.frameNavigated') waiting.clear(); // Chrome does not tell the end of what the page before had asked for
    if (method === 'Network.requestWillBeSent') waiting.set(params.requestId, params.request.url);
    if (method === 'Network.loadingFinished' || method === 'Network.loadingFailed') waiting.delete(params.requestId);
    if (!calls.has(id)) return;
    if (error) calls.get(id).failed(new Error(error.message)); else calls.get(id).done(result);
    calls.delete(id);
  };
  for (const part of ['Runtime', 'Page', 'Network']) await send(`${part}.enable`);
}

/** In the page: the first element on screen that `selector` finds and that has `text` in it. */
const seek = (selector, text = '') => [...document.querySelectorAll(selector)].find(e => e.offsetParent && e.textContent.includes(text));
/** Runs a function in the page; it may use seek(). */
export async function page(what, ...args) {
  const { result, exceptionDetails: wrong } = await send('Runtime.evaluate',
    { expression: `{ const seek = ${seek}; (${what})(...${JSON.stringify(args)}) }`, awaitPromise: true, returnByValue: true });
  if (wrong) throw new Error(wrong.exception?.description || wrong.text);
  return result.value;
}
/** Waits until a function is true in the page (ten minutes at most). */
export async function until(what, ...args) {
  for (let k = 0; k < 6000; k++) {
    if (await page(what, ...args).catch(() => false)) return;
    await sleep(100);
  }
  throw new Error(`the page did not get there: ${what} ${args.join(' ')}`);
}
