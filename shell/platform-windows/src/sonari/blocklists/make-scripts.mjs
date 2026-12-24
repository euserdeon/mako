// Puts uBlock Origin's page scripts ("scriptlets") together for Sonari's blocker, as they are, but
// for their comments.
//
//   node make-scripts.mjs <uBlock>/src/js/resources <its version>
//
// It writes `scripts.js` beside itself: each function after a line that names it and those it
// needs, and at the end a line for each name a filter may ask for a script by. The blocker hands a
// page only the functions its site needs.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [, , from, version] = process.argv;
const here = dirname(fileURLToPath(import.meta.url));
const { builtinScriptlets } = await import(pathToFileURL(join(from, 'scriptlets.js')));

const byName = new Map(builtinScriptlets.map(s => [s.name, s]));

// `text` without comments. A `/` may also begin a regular expression, and quotes hold anything.
const bare = text => {
    let out = '';
    for (let i = 0; i < text.length; ) {
        const two = text.slice(i, i + 2);
        if (two === '//') { while (i < text.length && text[i] !== '\n') { i++; } continue; }
        if (two === '/*') { i = text.indexOf('*/', i) + 2; continue; }
        const c = text[i];
        const opens = c === '/' && /(?:^|[(,=:[!&|?{};+\-*%<>~^]|\b(?:return|typeof|case|in|of))\s*$/.test(out);
        if (c !== '"' && c !== "'" && c !== '`' && opens === false) { out += c; i++; continue; }
        let j = i + 1;
        for (let inClass = false; j < text.length; j++) {
            if (text[j] === '\\') { j++; continue; }
            if (opens && text[j] === '[') { inClass = true; }
            if (opens && text[j] === ']') { inClass = false; }
            if (text[j] === c && inClass === false) { break; }
        }
        out += text.slice(i, j + 1);
        i = j + 1;
    }
    return out.split('\n').map(line => line.trimEnd()).filter(line => line !== '').join('\n');
};

const ascii = text => text.replace(/[^\n -~]/g, c => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const licence = readFileSync(join(from, 'scriptlets.js'), 'utf8').match(/^\/\*[^]*?\*\//)[0];
const scripts = builtinScriptlets.filter(s => s.name.endsWith('.fn') === false);

const used = new Set();
const use = s => {
    if (used.has(s)) { return; }
    used.add(s);
    for (const name of s.dependencies ?? []) {
        if (byName.has(name) === false) { throw new Error(`${s.name} needs ${name}, which is not there`); }
        use(byName.get(name));
    }
};
scripts.forEach(use);

let out = `${licence}\n\n// uBlock Origin ${version}, put together by make-scripts.mjs.\n`;
for (const s of used) {
    const needs = (s.dependencies ?? []).map(name => byName.get(name).fn.name);
    out += `//@ ${[s.fn.name, ...needs].join(' ')}\n${ascii(bare(s.fn.toString()))}\n`;
}
for (const s of scripts) {
    const names = new Set([s.name, ...s.aliases ?? []].map(name => name.replace(/\.js$/, '')));
    out += `//= ${s.fn.name} ${s.requiresTrust ? 'trusted' : 'any'} ${[...names].join(' ')}\n`;
}
writeFileSync(join(here, 'scripts.js'), out);
console.log(`${scripts.length} scripts, ${used.size} functions, ${out.length >> 10} KB`);
