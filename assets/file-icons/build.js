// node build.js: draws the icons of files and packs them for the program, in shell/finder-render/src/file_art/.
// Needs @resvg/resvg-js (NODE_PATH). See README.md.
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const { Resvg } = require('@resvg/resvg-js');
const SIDE = 256;
const fonts = path.join(__dirname, '../../crates/mako-ui/assets/ipanema'), out = path.join(__dirname, '../../shell/finder-render/src/file_art');
const fontFiles = fs.readdirSync(fonts).filter(f => f.endsWith('.ttf')).map(f => path.join(fonts, f));
const drawn = (svg, w) => new Resvg(svg, { fitTo: { mode: 'width', value: w }, font: { loadSystemFonts: false, fontFiles, defaultFontFamily: 'Mako Sans' } });

// Premultiplied RGBA, each pixel the average of four: a drawing at twice the size has better edges than one at its own.
function picture(svg) {
  const from = drawn(svg, SIDE * 2).render().pixels, to = Buffer.alloc(SIDE * SIDE * 4), row = SIDE * 8;
  for (let y = 0; y < SIDE; y++) for (let x = 0; x < SIDE; x++) for (let c = 0; c < 4; c++) {
    const i = y * 2 * row + x * 8 + c;
    to[(y * SIDE + x) * 4 + c] = (from[i] + from[i + 4] + from[i + row] + from[i + row + 4] + 2) >> 2;
  }
  return to;
}

// How wide a name may be in a drawing, of 512, before its letters get smaller.
const ROOM = { notes: 286 }, MOST = 400;
function named(name, svg, text) {
  // The side of the cube is narrow: only a short name has letters as large as the rest.
  if (name === 'cube' && text.length <= 3) svg = svg.replace('font-size="62"', 'font-size="74"');
  const size = Number(/font-size="(\d+)"[^>]*>NAME/.exec(svg)[1]);
  const wide = drawn(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2048 512"><text x="1024" y="256" font-family="Mako Sans" font-size="${size}" text-anchor="middle">${text}</text></svg>`, 2048).getBBox().width;
  const fits = Math.min(size, Math.floor(size * (ROOM[name] || MOST) / wide));
  if (fits < size) { svg = svg.replaceAll(`font-size="${size}"`, `font-size="${fits}"`); console.log(`${text} at ${fits} of ${size}`); }
  return svg.replaceAll('NAME', text);
}

// Greys carry two planes, light and alpha; colours carry four, as BGRA. Each row is kept as what changes from the one above.
const blobs = []; let end = 0;
function pack(pixels, [x0, y0, w, h], colour) {
  const planes = colour ? [2, 1, 0, 3] : [0, 3], raw = Buffer.alloc(planes.length * w * h); let at = 0;
  for (const c of planes) for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const here = pixels[((y0 + y) * SIDE + x0 + x) * 4 + c], above = y ? pixels[((y0 + y - 1) * SIDE + x0 + x) * 4 + c] : 0;
    raw[at++] = here - above;
  }
  const blob = zlib.deflateRawSync(raw, { level: 9, memLevel: 9 }); blobs.push(blob);
  const start = end; end += blob.length;
  return `${start}, ${blob.length}`;
}

const lists = JSON.parse(fs.readFileSync(path.join(__dirname, 'files.json'), 'utf8')), drawings = [], files = [];
const read = (name) => fs.readFileSync(path.join(__dirname, name + '.svg'), 'utf8').trim(), whole = [0, 0, SIDE, SIDE];
Object.entries(lists).forEach(([name, list], n) => {
  const svg = read(name), has = svg.includes('NAME'), full = picture(svg.replaceAll('NAME', '')), small = picture(read(name + '-small'));
  let colour = false;
  for (const p of [full, small]) for (let i = 0; i < p.length; i += 4) colour ||= p[i] !== p[i + 1] || p[i] !== p[i + 2];
  drawings.push(`    drawing([${pack(full, whole, colour)}], [${pack(small, whole, colour)}], ${colour}), // ${name}`);
  for (const ext of list.split(' ')) {
    if (files.some(f => f.ext === ext)) throw Error('twice: ' + ext);
    if (!has) { files.push({ ext, line: `    file("${ext}", ${n}, [0; 4], [0; 2]),` }); continue; }
    const its = picture(named(name, svg, ext.toUpperCase())); let [l, t, r, b] = [SIDE, SIDE, 0, 0];
    for (let y = 0; y < SIDE; y++) for (let x = 0; x < SIDE; x++) if (its.readUInt32LE((y * SIDE + x) * 4) !== full.readUInt32LE((y * SIDE + x) * 4)) { l = Math.min(l, x); t = Math.min(t, y); r = Math.max(r, x + 1); b = Math.max(b, y + 1); }
    if (r <= l) throw Error('no name on ' + ext);
    const at = [l, t, r - l, b - t];
    files.push({ ext, line: `    file("${ext}", ${n}, [${at.join(', ')}], [${pack(its, at, colour)}]),` });
  }
});
files.sort((a, b) => (a.ext < b.ext ? -1 : 1));
fs.mkdirSync(out, { recursive: true });
fs.writeFileSync(path.join(out, 'art.bin'), Buffer.concat(blobs));
fs.writeFileSync(path.join(out, 'table.rs'), `//! Made by \`assets/file-icons/build.js\`, with \`art.bin\`: change what it reads, not this.

use super::{Drawing, File, drawing, file};

#[rustfmt::skip]
pub static DRAWINGS: [Drawing; ${drawings.length}] = [
${drawings.join('\n')}
];

/// By extension, in order.
#[rustfmt::skip]
pub static FILES: [File; ${files.length}] = [
${files.map(f => f.line).join('\n')}
];
`);
console.log(`${drawings.length} drawings, ${files.length} extensions, ${Math.round(end / 1024)} KB`);
