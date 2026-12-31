// The skill for players' AI agents (skills/gtopen) against the app it describes:
// its endpoints exist, its preflop game is the one the page would build, and
// its links lead somewhere. What the examples answer needs a running GTOpen.
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { blockersConfig } from '../web/js/preflop_blockers.js';
import { NEW_GAME_MODEL, createLeafNet } from '../web/js/preflop_leafnet.js';
import { positionsFor } from '../web/js/seat_names.js';

const repo = new URL('../', import.meta.url);
const skill = new URL('skills/gtopen/', repo);
const read = url => readFileSync(url, 'utf8');
const pages = ['SKILL.md', ...readdirSync(new URL('references/', skill)).map(name => `references/${name}`)];

// what an agent sees before it opens the skill (the limits of the open standard)
const [, head] = /^---\n([\s\S]*?)\n---\n/.exec(read(new URL('SKILL.md', skill)));
const field = name => new RegExp(`^${name}: (.+)$`, 'm').exec(head)?.[1] ?? '';
assert.equal(field('name'), 'gtopen', 'the name is that of the folder');
assert.ok(field('description').length > 0 && field('description').length <= 1024);
assert.ok(field('compatibility').length <= 500);
assert.ok(!/: /.test(field('description') + field('compatibility')), 'a colon would need quotes in YAML');

const server = ['main.rs', 'multiway_api.rs', 'multiway4_api.rs'].map(name => read(new URL(`crates/server/src/${name}`, repo))).join('');
const slug = title => title.toLowerCase().replace(/[^\w\- ]/g, '').replaceAll(' ', '-');
const headings = text => [...text.matchAll(/^#+ (.+)$/gm)].map(m => slug(m[1]));
for (const page of pages) {
  const at = new URL(page, skill), text = read(at);
  for (const [path] of text.matchAll(/\/api\/[a-z0-9/_-]+/g)) {
    assert.ok(server.includes(path.endsWith('/') ? path : `"${path}"`), `${page}: the server has no ${path}`);
  }
  for (const [, link] of text.matchAll(/\]\(([^)]+)\)/g)) {
    const own = link.replace('https://github.com/MatthewPDingle/GTOpen/blob/master/', repo.href);
    if (own.startsWith('http')) continue;
    assert.ok(own !== link || !link.startsWith('../../'), `${page}: ${link} leaves the folder, which is installed alone`);
    const [file, part] = own.split('#'), target = file ? new URL(file, at) : at;
    assert.ok(existsSync(target), `${page}: ${link}`);
    if (part) assert.ok(headings(read(target)).includes(part), `${page}: no heading for ${link}`);
  }
}

// the game: how the page values the hands of a new one, and its seats
const preflop = read(new URL('references/preflop.md', skill));
const [, body] = /^game = (\{[\s\S]*?\})\n/m.exec(preflop);
const game = JSON.parse(body.replace(/#.*$/gm, '').replaceAll('True', 'true').replaceAll('False', 'false'));
const level = +/SERVER_LEVEL: u32 = (\d+);/.exec(read(new URL('crates/server/src/version.rs', repo)))[1];
const nets = createLeafNet();
nets.server({ server_level: level });
const model = { realization: NEW_GAME_MODEL, ...nets.config(true), ...blockersConfig(false, level, 6) };
for (const [key, value] of Object.entries(model)) assert.equal(game[key], value, `${key} of a new game`);
assert.deepEqual(game.positions, positionsFor(6));
assert.ok(preflop.includes(`\`${positionsFor(9).join(' ')}\``), 'the seats of nine players');

console.log('skill: ok');
