// One highlight's scene, alone and as large as the window, for `record.ts` to film. Time here goes
// on only when `next` is called.
import type { MakoGlass } from '../src/glass/mako-glass.ts';
import { MakoGlass as Glass } from '../src/glass/mako-glass.ts';
import { GlassRenderer } from '../src/glass/renderer.ts';
import { PRESETS } from '../src/glass/params.ts';
import './scenes.css';
import { shows } from './shows.ts';
import { Stage } from './stage.ts';

/**
 * Wet Ice, the strongest of the app's own presets: these cards are about the glass. Its edge is
 * thinner here, because the curves of opposite sides would meet in the middle of small pieces.
 */
const WET = { ...PRESETS.wetIce, bevel: 13, blur: 0.8 };

/** The part of the photo behind each scene: its middle and its width, in the photo's pixels. */
const VIEWS: Record<string, [x: number, y: number, width: number]> = {
  dock: [1720, 1050, 3000],
  spotlight: [2300, 820, 2500],
  finder: [1100, 1000, 2300],
  menubar: [2900, 780, 2100],
  switcher: [1700, 1150, 2500],
  calendar: [1150, 760, 2300],
};

const name = new URLSearchParams(location.search).get('show') ?? 'dock';
const frame = () => new Promise((done) => requestAnimationFrame(done));

async function ready() {
  GlassRenderer.smooth = true;
  const photo = new Image();
  photo.src = '/record/carina.webp';
  document.body.dataset.show = name;
  document.body.append(document.querySelector<HTMLTemplateElement>(`#${name}`)!.content);
  const scene = document.querySelector<MakoGlass>('mako-glass')!;
  scene.mode = 'dark';
  scene.profile = WET;
  scene.painter = (ctx, w, h) => paintPhoto(ctx, w, h, photo, VIEWS[name]);
  await Promise.all([photo.decode(), document.fonts.load('600 16px "Gabarito Variable"')]);
  await document.fonts.ready;
  const stage = new Stage(scene);
  stage.set(shows[name](stage));
  scene.repaint();
  // Once time runs it waits for nothing, so the glass compiles before it does.
  const glass = GlassRenderer.get()!;
  for (const kind of ['dock', 'menu'] as const) while (!glass.ready(kind)) await frame();
  for (const drawn = Glass.frames; Glass.frames < drawn + 3; scene.redraw()) await frame();

  let now = performance.now();
  let queue: FrameRequestCallback[] = [];
  window.requestAnimationFrame = (act) => queue.push(act);
  window.cancelAnimationFrame = () => {};
  const moving = new Set<Animation>();
  stage.play();
  return (ms: number) => {
    now += ms;
    const due = queue;
    queue = [];
    for (const act of due) act(now);
    for (const each of moving) each.currentTime = Number(each.currentTime) + ms;
    for (const each of document.getAnimations()) {
      if (moving.has(each)) continue;
      each.pause();
      each.currentTime = 0;
      moving.add(each);
    }
  };
}

Object.assign(window, { ready: ready().then((next) => Object.assign(window, { next })).then(() => true) });

/** A part of the photo. */
function paintPhoto(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  photo: HTMLImageElement,
  [cx, cy, width]: readonly [number, number, number],
) {
  ctx.fillStyle = '#0b131d';
  ctx.fillRect(0, 0, w, h);
  if (photo.complete && photo.naturalWidth) {
    const sh = Math.min((width * Math.max(h, w * 0.5)) / w, photo.naturalHeight);
    const sw = (sh * w) / h;
    const sx = Math.min(Math.max(cx - sw / 2, 0), photo.naturalWidth - sw);
    const sy = Math.min(Math.max(cy - sh / 2, 0), photo.naturalHeight - sh);
    ctx.drawImage(photo, sx, sy, sw, sh, 0, 0, w, h);
  }
  // Darker where the title is.
  const shade = ctx.createLinearGradient(0, 0, 0, h);
  shade.addColorStop(0, 'rgb(3 6 12 / 0.72)');
  shade.addColorStop(0.42, 'rgb(3 6 12 / 0.16)');
  shade.addColorStop(1, 'rgb(3 6 12 / 0.1)');
  ctx.fillStyle = shade;
  ctx.fillRect(0, 0, w, h);
}
