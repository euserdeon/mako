// The second screen: the laptops on the left, and beside them a line of glass that forms when the
// PC comes around.
import type { MakoGlass } from '../glass/mako-glass.ts';
import { paintSecond } from '../scenes/paint.ts';
import { loop, within } from './hero.ts';
import { media } from './media.ts';

/** The old words start to leave this long before the glass ones surface, in seconds. */
const LAG = 0.12;
/** How long the words take to form, in seconds. */
const FORMED = 1.7;
/** When the swell that brings them reaches the button below. */
const NUDGE = 0.45;

export function turn(scene: MakoGlass) {
  const section = scene.querySelector<HTMLElement>('.switch')!;
  const stage = scene.querySelector<HTMLElement>('.stage')!;
  const words = scene.querySelector<HTMLElement>('.runs')!;
  scene.mode = 'dark';
  let picture: ImageBitmap | null = null;
  scene.painter = (ctx, w, h) =>
    paintSecond(ctx, w, h, picture, {
      screen: { x: 0, y: 0, w, h },
      words: within(scene, words),
    });
  fetch('/screens/carina.webp')
    .then((reply) => reply.blob())
    .then(createImageBitmap)
    .then((image) => {
      picture = image;
      scene.repaint();
    })
    .catch(() => {}); // Without it the screen is simply dark.
  const animate = loop(scene);
  const link = scene.querySelector<HTMLElement>('.media')!;
  const button = media(scene, link, animate);
  const resized = new ResizeObserver(() => {
    button.measure();
    scene.repaint();
  });
  for (const element of [scene, stage, words, link]) resized.observe(element);
  // The letters are cut from the font, so they wait for it.
  document.fonts.ready.then(() => scene.repaint());
  if (scene.hasAttribute('data-flat')) return;

  section.dataset.live = '';
  scene.form(words, 0);
  let time = -LAG;
  const forming = animate((dt) => {
    if (time < NUDGE && time + dt >= NUDGE) button.wobble();
    time += dt;
    scene.form(words, time < FORMED ? Math.max(time, 0) : Infinity);
    return time < FORMED;
  });
  const form = () => {
    section.dataset.there = '';
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) time = FORMED;
    forming();
  };
  // The laptops are a separate, larger file: the hero is up and idle before it is asked for.
  const load = () =>
    Promise.all([import('../switch/switch.ts'), document.fonts.ready])
      .then(async ([{ start }]) => {
        await scene.prepare(words);
        await start(stage, form);
      })
      .catch(() => {
        delete section.dataset.live;
        scene.form(words, Infinity);
      });
  const idle = window.requestIdleCallback ?? ((run: () => void) => setTimeout(run, 200));
  if (document.readyState === 'complete') idle(load);
  else addEventListener('load', () => idle(load), { once: true });
}
