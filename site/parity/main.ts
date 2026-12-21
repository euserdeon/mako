// Draws the cases `cargo run` rendered with the app's HLSL, with the site's GLSL, and compares
// them channel by channel. Development only: not part of the build.
import spec from './cases.json';
import { dockUniforms, menuUniforms, PRESETS, type DockHover, type Mode, type Preset } from '../src/glass/params.ts';
import { Backdrop, GlassRenderer } from '../src/glass/renderer.ts';

const { width, height, shapes } = spec;
const view = { x: 0, y: 0, w: width, h: height };

/** The same integer pattern as `backdrop` in `parity/src/main.rs`. */
function backdrop(): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const image = new ImageData(width, height);
  for (let y = 0, i = 0; y < height; y++) {
    for (let x = 0; x < width; x++, i += 4) {
      const line = (x * 3 + y * 5) % 47 < 5 || y % 29 < 2 ? 255 : 0;
      const block = ((Math.floor(x / 40) + Math.floor(y / 40)) % 2) * 90;
      image.data[i] = Math.max(Math.floor((x * 255) / width), line);
      image.data[i + 1] = Math.max((Math.floor((y * 200) / height) + block) % 256, line);
      image.data[i + 2] = 255 - Math.floor(((x + y) * 255) / (width + height));
      image.data[i + 3] = 255;
    }
  }
  canvas.getContext('2d')!.putImageData(image, 0, 0);
  return canvas;
}

function show(label: string, data: Uint8Array) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  canvas.title = label;
  const image = new ImageData(width, height);
  for (let i = 0; i < data.length; i += 4) {
    const a = data[i + 3] || 1;
    for (let c = 0; c < 3; c++) image.data[i + c] = Math.min((data[i + c] * 255) / a, 255);
    image.data[i + 3] = data[i + 3];
  }
  canvas.getContext('2d')!.putImageData(image, 0, 0);
  document.querySelector('#shots')!.append(canvas);
}

async function run() {
  const renderer = GlassRenderer.get()!;
  while (!renderer.ready('dock') || !renderer.ready('menu')) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  const held = new Backdrop();
  renderer.upload(held, backdrop(), view, true);
  const rows = [];
  for (const item of spec.cases) {
    const mode = item.mode as Mode;
    const profile = PRESETS[item.preset as Preset];
    const dock = item.kind === 'dock';
    const tiled = item.kind === 'tiles';
    const uniforms = dock
      ? dockUniforms(shapes.dock, shapes.dock.radius, mode, profile, item.hover as unknown as DockHover)
      : menuUniforms(tiled ? shapes.tiles : [shapes.card], tiled, item.kind === 'standard', mode, profile, 1);
    renderer.draw(dock ? 'dock' : 'menu', uniforms, held, view);
    const mine = renderer.read(view);
    const reply = await fetch(`./out/${item.name}.bin`);
    const app = new Uint8Array(await reply.arrayBuffer());
    if (app.length !== mine.length) throw new Error(`${item.name}: run \`cargo run\` first`);
    let max = 0;
    let off = 0;
    let sum = 0;
    for (let i = 0; i < app.length; i++) {
      const d = Math.abs(app[i] - mine[i]);
      max = Math.max(max, d);
      sum += d;
      if (d > 1) off++;
    }
    rows.push({ name: item.name, max, off, mean: +(sum / app.length).toFixed(4) });
    if (item.preset === 'tahoe') {
      show(`${item.name} app`, app);
      show(`${item.name} site`, mine);
    }
  }
  Object.assign(window, { parity: rows });
  document.querySelector('#report')!.textContent = [
    'largest difference (of 255) | channels off by more than 1 | mean',
    ...rows.map((r) => `${r.name.padEnd(26)} ${r.max}  ${r.off}  ${r.mean}`),
  ].join('\n');
}
run();
