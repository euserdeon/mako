// The outline of a line of text, as distances: what lets words be cut from the Dock's glass.

/** Room around the words, in CSS pixels. */
export const PAD = 14;
const FAR = 1e20;

export type Letters = {
  w: number;
  h: number;
  /** The element's width when it was cut, in CSS pixels. */
  width: number;
  /** Per pixel: distance to the edge in CSS pixels (negative inside), then the way out. */
  field: Float32Array;
  /** Half the width of the thickest stroke, in CSS pixels. */
  half: number;
};

/** One pass of the exact distance transform (Felzenszwalb and Huttenlocher), over squares. */
function pass(grid: Float64Array, start: number, stride: number, n: number, work: Work) {
  const { f, v, z } = work;
  for (let q = 0; q < n; q++) f[q] = grid[start + q * stride];
  let k = 0;
  v[0] = 0;
  z[0] = -FAR;
  z[1] = FAR;
  for (let q = 1; q < n; q++) {
    let s: number;
    do {
      const r = v[k];
      s = (f[q] - f[r] + q * q - r * r) / (q - r) / 2;
    } while (s <= z[k] && --k > -1);
    k++;
    v[k] = q;
    z[k] = s;
    z[k + 1] = FAR;
  }
  k = 0;
  for (let q = 0; q < n; q++) {
    while (z[k + 1] < q) k++;
    const r = v[k];
    grid[start + q * stride] = f[r] + (q - r) ** 2;
  }
}
type Work = { f: Float64Array; v: Uint16Array; z: Float64Array };

/** Signed distances to the edge of `alpha` (0 to 255), negative inside. */
export function distances(alpha: ArrayLike<number>, w: number, h: number): Float32Array {
  const outer = new Float64Array(w * h);
  const inner = new Float64Array(w * h);
  for (let i = 0; i < w * h; i++) {
    const a = alpha[i] / 255;
    outer[i] = a >= 1 ? 0 : a <= 0 ? FAR : Math.max(0, 0.5 - a) ** 2;
    inner[i] = a >= 1 ? FAR : a <= 0 ? 0 : Math.max(0, a - 0.5) ** 2;
  }
  const n = Math.max(w, h);
  const work = { f: new Float64Array(n), v: new Uint16Array(n), z: new Float64Array(n + 1) };
  for (const grid of [outer, inner]) {
    for (let x = 0; x < w; x++) pass(grid, x, w, h, work);
    for (let y = 0; y < h; y++) pass(grid, y * w, 1, w, work);
  }
  return Float32Array.from(outer, (d, i) => Math.sqrt(d) - Math.sqrt(inner[i]));
}

/** Averages each pixel with its neighbours, so the ridge down the middle of a stroke is soft. */
function soften(field: Float32Array, w: number, h: number, reach: number) {
  const out = new Float32Array(field.length);
  const line = (from: Float32Array, to: Float32Array, stride: number, count: number, n: number, step: number) => {
    for (let c = 0; c < count; c++) {
      const at = (i: number) => from[c * step + Math.min(Math.max(i, 0), n - 1) * stride];
      let sum = 0;
      for (let i = -reach; i <= reach; i++) sum += at(i);
      for (let i = 0; i < n; i++) {
        to[c * step + i * stride] = sum / (reach * 2 + 1);
        sum += at(i + reach + 1) - at(i - reach);
      }
    }
  };
  line(field, out, 1, h, w, w);
  const result = new Float32Array(field.length);
  line(out, result, w, w, h, 1);
  return result;
}

/** Cuts `element`'s single line of text, letter by letter from where the page put each one. */
export function cut(element: HTMLElement, dpr: number): Letters | null {
  const node = element.firstChild;
  const box = element.getBoundingClientRect();
  if (!(node instanceof Text) || !box.width) return null;
  // Finer than the screen, or the curves show the steps they were measured from.
  const fine = Math.max(dpr, 2);
  const canvas = document.createElement('canvas');
  const w = (canvas.width = Math.round((box.width + PAD * 2) * fine));
  const h = (canvas.height = Math.round((box.height + PAD * 2) * fine));
  const ctx = canvas.getContext('2d', { willReadFrequently: true })!;
  const style = getComputedStyle(element);
  ctx.scale(fine, fine);
  ctx.translate(PAD - box.x, PAD - box.y);
  ctx.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const { fontBoundingBoxAscent: ascent, fontBoundingBoxDescent: descent } = ctx.measureText('x');
  const range = document.createRange();
  for (let i = 0; i < node.data.length; i++) {
    range.setStart(node, i);
    range.setEnd(node, i + 1);
    const letter = range.getBoundingClientRect();
    if (!node.data[i].trim() || !letter.width) continue;
    const baseline = letter.y + (letter.height - ascent - descent) / 2 + ascent;
    ctx.fillText(node.data[i], letter.x, baseline);
  }
  const pixels = ctx.getImageData(0, 0, w, h).data;
  const alpha = new Uint8Array(w * h);
  for (let i = 0; i < alpha.length; i++) alpha[i] = pixels[i * 4 + 3];
  const distance = distances(alpha, w, h);
  const reach = Math.round(fine);
  const smooth = soften(soften(distance, w, h, reach), w, h, reach);
  const field = new Float32Array(w * h * 4);
  let half = 1;
  for (let y = 0, i = 0; y < h; y++) {
    const up = y > 0 ? w : 0;
    const down = y < h - 1 ? w : 0;
    for (let x = 0; x < w; x++, i++) {
      field[i * 4] = distance[i] / fine;
      field[i * 4 + 1] = (smooth[x < w - 1 ? i + 1 : i] - smooth[x > 0 ? i - 1 : i]) / 2;
      field[i * 4 + 2] = (smooth[i + down] - smooth[i - up]) / 2;
      if (-distance[i] > half) half = -distance[i];
    }
  }
  return { w, h, width: box.width, field, half: half / fine };
}
