// Every page file (web/js) imports what it takes from another one. A name that is not there stops the page only when
// that line runs, which can be one tag on one tab. node tools/test_page_names.mjs
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const dir = process.argv[2] ? pathToFileURL(`${process.argv[2]}/`) : new URL('../web/js/', import.meta.url);
const IMPORT = /^import\s+([\s\S]*?)\s+from\s+['"][^'"]+['"];?/gm;
const pages = readdirSync(dir).filter(f => f.endsWith('.js')).map(f => {
  const text = readFileSync(new URL(f, dir), 'utf8');
  return {
    f,
    imports: [...text.matchAll(IMPORT)].map(m => m[1]).join(' '),
    code: text.replace(IMPORT, '').replace(/^\s*(\/\/|\/?\*).*$/gm, ''), // without the lines that are comments
  };
});
const home = new Map();
for (const { f, code } of pages) for (const [, name] of code.matchAll(/^export\s+(?:async\s+)?(?:function\*?|const|let|class)\s+(\w+)/gm)) home.set(name, f);

const missing = [];
for (const { f, imports, code } of pages) {
  for (const [name, from] of home) {
    if (from === f || new RegExp(`\\b${name}\\b`).test(imports)) continue;
    // called by its bare name, and nothing here has that name: no variable, parameter or method
    const called = new RegExp(`(^|[^\\w$.'"\`-])${name}\\(`, 'm').test(code);
    const own = new RegExp(`(function\\*?|const|let|class)\\s+${name}\\b|[({[,]\\s*(\\.\\.\\.)?${name}\\s*[,:=)}\\]]|\\b${name}\\s*=>|^\\s*(async\\s+|static\\s+)?${name}\\s*\\([^)]*\\)\\s*\\{`, 'm').test(code);
    if (called && !own) missing.push(`${f}: ${name} (${from})`);
  }
}
assert.ok(pages.length > 70 && home.size > 600, `${pages.length} files, ${home.size} names`);
assert.deepEqual(missing, []);
console.log('page names: ok');
