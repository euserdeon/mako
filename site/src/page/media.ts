// The "View Media" button and what it opens. The pill wobbles like jelly when it is touched, with
// light running around its edge, and when pressed it grows into the picture itself.
import type { MakoGlass } from '../glass/mako-glass.ts';
import type { Rect } from '../glass/params.ts';
import { Spring } from '../glass/spring.ts';
import { within, type Animate } from './hero.ts';

const still = matchMedia('(prefers-reduced-motion: reduce)');
const JELLY = { stiffness: 260, damping: 9 };
const SHINE = { stiffness: 26, damping: 9 };
const SWELL = { stiffness: 320, damping: 17 };
// Opening: it widens first and the height follows, as something liquid would.
const PLACE = { stiffness: 190, damping: 24 };
const WIDE = { stiffness: 240, damping: 25 };
const TALL = { stiffness: 150, damping: 20 };

const clamp = (x: number) => Math.min(Math.max(x, 0), 1);
const mix = (a: number, b: number, t: number) => a + (b - a) * t;

export function media(scene: MakoGlass, button: HTMLElement, animate: Animate) {
  const label = button.firstElementChild as HTMLElement;
  /** How much wider, and flatter, it is than at rest. */
  const jelly = new Spring(0);
  const size = new Spring(1);
  /** Turns of the light around its edge, in percent. */
  const shine = new Spring(0);
  // Percentages, so a spring comes to rest well under a pixel from its place.
  const [place, wide, tall] = [new Spring(0), new Spring(0), new Spring(0)];
  let box: Rect = { x: 0, y: 0, w: 0, h: 0 };

  /** The pill without the picture, in `scene`'s coordinates. */
  const pill = (): Rect => {
    const w = (box.w + box.h * 0.6 * jelly.value) * size.value;
    const h = box.h * (1 - 0.35 * jelly.value) * size.value;
    return { x: box.x + (box.w - w) / 2, y: box.y + (box.h - h) / 2, w, h };
  };

  const dialog = document.querySelector<HTMLDialogElement>('.viewer')!;
  const scrim = dialog.querySelector<HTMLElement>('.scrim')!;
  const figure = dialog.querySelector<HTMLElement>('figure')!;
  const shots = [...figure.children] as (HTMLImageElement | HTMLVideoElement)[];

  const draw = () => {
    const at = pill();
    const open = wide.value / 100;
    button.style.transform = size.value === 1 ? '' : `scale(${size.value})`;
    label.style.opacity = String(clamp(1 - open * 8));
    let glass = at;
    if (dialog.open) {
      const origin = scene.getBoundingClientRect();
      const w = mix(at.w, figure.offsetWidth, open);
      const h = mix(at.h, figure.offsetHeight, tall.value / 100);
      const x = mix(origin.x + at.x + at.w / 2, innerWidth / 2, place.value / 100);
      const y = mix(origin.y + at.y + at.h / 2, innerHeight / 2, place.value / 100);
      // Scaled to cover the shape and clipped to it: nothing is laid out again on the way.
      const scale = Math.max(w / figure.offsetWidth, h / figure.offsetHeight);
      const cut = (whole: number, part: number) => Math.max((whole - part / scale) / 2, 0);
      const radius = mix(at.h / 2, 18, clamp(tall.value / 100)) / scale;
      figure.style.transform = `translate(${x - innerWidth / 2}px, ${y - innerHeight / 2}px) scale(${scale})`;
      figure.style.clipPath = `inset(${cut(figure.offsetHeight, h)}px ${cut(figure.offsetWidth, w)}px round ${radius}px)`;
      figure.style.opacity = String(clamp((open - 0.03) * 6));
      scrim.style.opacity = String(clamp(place.value / 100));
      // Once the picture is solid there is no glass to see behind it.
      glass = open < 0.3 ? { x: x - origin.x - w / 2, y: y - origin.y - h / 2, w, h } : { ...at, w: 0 };
    }
    scene.place(button, {
      ...glass,
      radius: Math.min(glass.h, box.h * 1.4) / 2,
      light: {
        turn: (shine.value / 100) * Math.PI * 2,
        power: 2 + Math.min(Math.abs(shine.velocity) / 60, 3),
      },
    });
  };

  const springs: [Spring, typeof SWELL][] = [
    [size, SWELL],
    [jelly, JELLY],
    [shine, SHINE],
    [place, PLACE],
    [wide, WIDE],
    [tall, TALL],
  ];
  const wake = animate((dt) => {
    for (const [spring, feel] of springs) {
      if (still.matches) spring.jump(spring.target);
      else spring.step(dt, feel);
    }
    const moving = springs.some(([spring]) => !spring.settled);
    if (!moving && dialog.open && !wide.target) dialog.close();
    draw();
    return moving;
  });

  const wobble = () => {
    jelly.velocity = 11;
    shine.target = Math.ceil(shine.value / 100 + 0.5) * 100;
    wake();
  };
  const swell = (target: number) => () => {
    size.target = target;
    wake();
  };
  const [rest, over] = [swell(1), swell(1.07)];
  button.addEventListener('pointerenter', (event) => {
    if (event.pointerType !== 'mouse') return;
    over();
    wobble();
  });
  button.addEventListener('pointerdown', swell(0.92));
  button.addEventListener('pointerup', (event) => (event.pointerType === 'mouse' ? over : rest)());
  button.addEventListener('pointerleave', rest);
  button.addEventListener('pointercancel', rest);

  let shown = 0;
  const show = (index: number) => {
    shown = (index + shots.length) % shots.length;
    shots.forEach((shot, i) => {
      shot.hidden = i !== shown;
      if (shot instanceof HTMLVideoElement) shot.pause();
    });
    // The attributes: the properties are 0 until it loads.
    const [width, height] = ['width', 'height'].map((side) => shots[shown].getAttribute(side));
    figure.style.setProperty('--ratio', String(Number(width) / Number(height)));
  };
  const steps = [...dialog.querySelectorAll<HTMLElement>('[data-step]')];
  for (const step of steps) {
    step.hidden = shots.length < 2;
    step.addEventListener('click', () => show(shown + Number(step.dataset.step)));
  }

  const aim = (target: number) => {
    for (const spring of [place, wide, tall]) spring.target = target;
    dialog.toggleAttribute('data-open', target > 0);
    wake();
  };
  button.addEventListener('click', (event) => {
    // With a modifier key it is an ordinary link to the picture.
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    size.target = 1;
    if (!dialog.open) {
      show(0);
      dialog.showModal();
      document.documentElement.style.overflow = 'hidden';
    }
    aim(100);
  });
  dialog.addEventListener('cancel', (event) => {
    event.preventDefault();
    aim(0);
  });
  dialog.addEventListener('close', () => {
    document.documentElement.style.overflow = '';
    for (const spring of [place, wide, tall]) spring.jump(0);
    for (const shot of shots) if (shot instanceof HTMLVideoElement) shot.pause();
    dialog.removeAttribute('data-open');
    draw();
  });
  dialog.addEventListener('click', ({ target }) => {
    if (target === scrim || (target as Element).closest('.close')) aim(0);
  });
  dialog.addEventListener('keydown', ({ key }) => {
    if (shots.length < 2 || document.activeElement instanceof HTMLVideoElement) return;
    if (key === 'ArrowRight') show(shown + 1);
    if (key === 'ArrowLeft') show(shown - 1);
  });

  const measure = () => {
    button.style.transform = '';
    box = within(scene, button);
    draw();
  };
  addEventListener('resize', measure);
  measure();

  return { measure, wobble };
}
