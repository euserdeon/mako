// What stands behind the glass: the wave from Mako's logo at night, lit along its crest.
import type { Rect } from '../glass/params.ts';

type Ctx = CanvasRenderingContext2D;
type Hill = { at: number; height: number; spread: number };
type Ridge = {
  /** The flat water's height, and the hills on it, in pixels. */
  base: number;
  hills: Hill[];
  /** Colour under the crest, fading into the dark over `fade` pixels. */
  glow: string;
  fade: number;
  rim: string;
};

const NIGHT = '#030508';

function ridgePath({ base, hills }: Ridge, w: number): Path2D {
  const path = new Path2D();
  const step = Math.max(w / 240, 3);
  for (let x = -step; x <= w + step; x += step) {
    let y = base;
    for (const { at, height, spread } of hills) y -= height * Math.exp(-(((x - at) / spread) ** 2));
    if (x < 0) path.moveTo(x, y);
    else path.lineTo(x, y);
  }
  return path;
}

function paintRidge(ctx: Ctx, ridge: Ridge, w: number, h: number) {
  const path = ridgePath(ridge, w);
  const main = ridge.hills[0];
  const top = ridge.base - main.height;
  const body = new Path2D(path);
  body.lineTo(w + 20, h + 20);
  body.lineTo(-20, h + 20);
  body.closePath();

  ctx.fillStyle = NIGHT;
  ctx.fill(body);
  ctx.save();
  ctx.clip(body);
  // Light gathers under the crest and dies away from it.
  ctx.translate(main.at, top);
  ctx.scale(Math.max(main.spread * 2.1, w * 0.3) / ridge.fade, 1);
  const light = ctx.createRadialGradient(0, 0, 0, 0, 0, ridge.fade);
  light.addColorStop(0, ridge.glow);
  light.addColorStop(0.45, `color-mix(in srgb, ${ridge.glow} 38%, ${NIGHT})`);
  light.addColorStop(1, NIGHT);
  ctx.fillStyle = light;
  ctx.fillRect(-w * 2, -ridge.fade, w * 4, ridge.fade * 2);
  ctx.restore();

  const reach = Math.max(main.spread * 2.4, w * 0.34);
  const rim = ctx.createLinearGradient(main.at - reach, 0, main.at + reach, 0);
  rim.addColorStop(0, 'rgb(255 255 255 / 0)');
  rim.addColorStop(0.5, ridge.rim);
  rim.addColorStop(1, 'rgb(255 255 255 / 0)');
  ctx.save();
  ctx.strokeStyle = rim;
  ctx.lineWidth = 2.5;
  ctx.shadowColor = ridge.glow;
  ctx.shadowBlur = 28;
  ctx.stroke(path);
  ctx.restore();
}

/** Where the glass stands. Each piece gets a lit crest behind it, or it would have nothing to bend. */
export type Stage = { face: Rect; button: Rect };

export function paintNight(ctx: Ctx, w: number, h: number, { face, button }: Stage) {
  ctx.fillStyle = NIGHT;
  ctx.fillRect(0, 0, w, h);
  const wide = (share: number, least: number) => Math.max(w * share, least);

  // A little light in the sky, so the face's upper edge stands out from the dark.
  const sky = ctx.createRadialGradient(0, 0, 0, 0, 0, face.w);
  sky.addColorStop(0, 'rgb(46 104 190 / 0.5)');
  sky.addColorStop(0.5, 'rgb(28 64 130 / 0.2)');
  sky.addColorStop(1, 'rgb(10 24 56 / 0)');
  ctx.save();
  ctx.translate(face.x + face.w / 2, face.y + face.h * 0.75);
  ctx.scale(1.5, 0.85);
  ctx.fillStyle = sky;
  ctx.fillRect(-face.w, -face.w, face.w * 2, face.w * 2);
  ctx.restore();

  const ridges: Ridge[] = [
    {
      base: face.y + face.h * 1.25,
      hills: [{ at: face.x + face.w * 0.1, height: face.h * 0.98, spread: wide(0.17, face.w * 0.5) }],
      glow: '#1a7f9c',
      fade: face.h * 1.8,
      rim: '#c9f3ff',
    },
    {
      base: face.y + face.h * 1.7,
      hills: [{ at: face.x + face.w * 0.86, height: face.h * 1.5, spread: wide(0.23, face.w * 0.62) }],
      glow: '#2a78f0',
      fade: face.h * 2.1,
      rim: '#ecf4ff',
    },
    {
      base: button.y + button.h * 2.6,
      hills: [{ at: button.x - button.w * 0.1, height: button.h * 2.5, spread: wide(0.22, button.w) }],
      glow: '#15788f',
      fade: button.h * 3.4,
      rim: '#d8f7ff',
    },
  ];
  for (const ridge of ridges) paintRidge(ctx, ridge, w, h);
}

/** Where the second screen and its glass words stand, in the coordinates of whoever paints. */
export type Cliffs = { screen: Rect; words: Rect };

/** The point of the picture that stands behind the words: the lit edge of the cliffs. */
const EDGE = { x: 0.64, y: 0.43 };

/**
 * The night sky over the line between the two screens, which is at `line`. Both paint it, so
 * neither ends there; it is plain colour, or the photo would show up in the first.
 */
export function paintSky(ctx: Ctx, w: number, line: number) {
  const [above, below] = [300, 460];
  const sky = ctx.createLinearGradient(0, line - above, 0, line + below);
  for (const [stop, alpha] of [
    [0, 0],
    [0.2, 0.1],
    [0.42, 0.42],
    [0.6, 0.6],
    [0.8, 0.3],
    [1, 0],
  ]) {
    sky.addColorStop(stop, `rgb(9 27 52 / ${alpha})`);
  }
  ctx.fillStyle = sky;
  ctx.fillRect(0, line - above, w, above + below);
}

/** The Cosmic Cliffs of the Carina Nebula. They come out of the sky. */
function paintCliffs(ctx: Ctx, picture: ImageBitmap, { screen, words }: Cliffs) {
  const ratio = picture.width / picture.height;
  const w = Math.max(screen.w * 1.3, screen.h * 1.2 * ratio);
  const h = w / ratio;
  const right = screen.x + screen.w;
  const x = Math.min(Math.max(words.x + words.w / 2 - w * EDGE.x, right - w), screen.x);
  const y = words.y + words.h / 2 - h * EDGE.y;

  // Dimmed, and gone at the top of the screen and at its foot.
  const layer = document.createElement('canvas');
  layer.width = picture.width;
  layer.height = picture.height;
  const part = layer.getContext('2d')!;
  part.drawImage(picture, 0, 0);
  const top = Math.min(Math.max((screen.y - y) / h, 0), 0.4);
  const foot = Math.min((screen.y + screen.h - y) / h, 1);
  const seen = part.createLinearGradient(0, 0, 0, layer.height);
  for (const [stop, alpha] of [
    [top, 0],
    [top + (0.5 - top) * 0.25, 0.05],
    [top + (0.5 - top) * 0.6, 0.2],
    [0.5, 0.3],
    [foot * 0.76, 0.22],
    [foot * 0.9, 0.07],
    [foot, 0],
  ]) {
    seen.addColorStop(stop, `rgb(0 0 0 / ${alpha})`);
  }
  part.globalCompositeOperation = 'destination-in';
  part.fillStyle = seen;
  part.fillRect(0, 0, layer.width, layer.height);
  ctx.drawImage(layer, x, y, w, h);
}

/** The second screen. */
export function paintSecond(ctx: Ctx, w: number, h: number, picture: ImageBitmap | null, at: Cliffs) {
  ctx.fillStyle = NIGHT;
  ctx.fillRect(0, 0, w, h);
  paintSky(ctx, w, at.screen.y);
  if (picture) paintCliffs(ctx, picture, at);
}
