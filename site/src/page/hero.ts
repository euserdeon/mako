// The page: the header's controls, Mako's face and a button, all of the Dock's glass over a dark sea.
import type { MakoGlass } from '../glass/mako-glass.ts';
import type { Rect } from '../glass/params.ts';
import { Spring } from '../glass/spring.ts';
import { paintNight, paintSky } from '../scenes/paint.ts';

const still = matchMedia('(prefers-reduced-motion: reduce)');
const dpr = () => Math.min(devicePixelRatio || 1, 2);

/** Adds a motion to the scene's one loop. `step` says whether it still moves; call the result to start. */
export type Animate = (step: (dt: number) => boolean) => () => void;

export function hero(scene: MakoGlass) {
  const eyes = scene.querySelector<HTMLElement>('.face')!;
  const link = scene.querySelector<HTMLElement>('.cta')!;
  const pills = [...scene.querySelectorAll<HTMLElement>('[data-glass="dock"]')];
  scene.mode = 'dark';
  scene.painter = (ctx, w, h) => {
    paintNight(ctx, w, h, { face: within(scene, eyes), button: within(scene, link) });
    paintSky(ctx, w, h);
  };
  const animate = loop(scene);
  const places = [
    face(scene, eyes, animate),
    ...pills.map((element) => pill(scene, element, animate)),
  ];

  // The web font and a wrapping headline move things without resizing them.
  const moved = new ResizeObserver(() => {
    for (const place of places) place();
    scene.repaint();
  });
  for (const element of [scene, eyes, ...pills, scene.querySelector('h1')!]) moved.observe(element);
}

/** `element`'s place in the scene, in CSS pixels. */
export function within(scene: MakoGlass, element: HTMLElement): Rect {
  const box = element.getBoundingClientRect();
  const origin = scene.getBoundingClientRect();
  return { x: box.x - origin.x, y: box.y - origin.y, w: box.width, h: box.height };
}

export function loop(scene: MakoGlass): Animate {
  const running = new Set<(dt: number) => boolean>();
  let frame = 0;
  let last = 0;
  const tick = (now: number) => {
    const dt = last ? (now - last) / 1000 : 1 / 120;
    last = now;
    for (const step of running) if (!step(dt)) running.delete(step);
    scene.flush();
    frame = running.size ? requestAnimationFrame(tick) : 0;
    if (!frame) last = 0;
  };
  return (step) => () => {
    running.add(step);
    frame ||= requestAnimationFrame(tick);
  };
}

const PULL = { stiffness: 190, damping: 13 };
const MELT = { stiffness: 210, damping: 17 };

/**
 * Mako's face. Press an eye and it winks or opens; pull it and it stretches away like a drop, runs
 * into the other one, and springs back when let go.
 */
function face(scene: MakoGlass, element: HTMLElement, animate: Animate) {
  const eyes = [...element.querySelectorAll<HTMLButtonElement>('button')].map((button) => ({
    button,
    x: new Spring(0),
    y: new Spring(0),
    open: new Spring(button.ariaPressed === 'true' ? 1 : 0),
    size: new Spring(1),
  }));
  const place = () => {
    const scale = dpr();
    const [a, b] = eyes.map(({ x, y, open, size }) => ({
      x: x.value * scale,
      y: y.value * scale,
      open: Math.min(Math.max(open.value, -0.2), 1.15),
      size: size.value,
    }));
    scene.pose(element, { ...within(scene, element), radius: 0 }, [a, b]);
  };
  const wake = animate((dt) => {
    let moving = false;
    for (const { x, y, open, size } of eyes) {
      for (const [spring, feel] of [
        [x, PULL],
        [y, PULL],
        [open, MELT],
        [size, MELT],
      ] as const) {
        if (still.matches) spring.jump(spring.target);
        else spring.step(dt, feel);
        moving ||= !spring.settled;
      }
    }
    place();
    return moving;
  });

  for (const { button, x, y, open, size } of eyes) {
    let from: { x: number; y: number } | null = null;
    let pulled = false;
    let over = false;
    const rest = () => {
      size.target = over ? 1.05 : 1;
      wake();
    };
    button.addEventListener('pointerenter', (event) => {
      over = event.pointerType === 'mouse';
      if (!from) rest();
    });
    button.addEventListener('pointerleave', () => {
      over = false;
      if (!from) rest();
    });
    button.addEventListener('pointerdown', (event) => {
      if (event.button) return;
      button.setPointerCapture(event.pointerId);
      from = { x: event.clientX, y: event.clientY };
      pulled = false;
      size.target = 0.9;
      wake();
    });
    button.addEventListener('pointermove', (event) => {
      if (!from) return;
      const dx = event.clientX - from.x;
      const dy = event.clientY - from.y;
      const far = Math.hypot(dx, dy);
      pulled ||= far > 5;
      if (!pulled) return;
      // It follows freely at first and resists more the further it goes.
      const limit = element.clientWidth * 0.6;
      const give = (limit * Math.tanh(far / limit)) / far;
      x.target = dx * give;
      y.target = dy * give;
      size.target = 1;
      wake();
    });
    const release = () => {
      if (!from) return;
      from = null;
      x.target = y.target = 0;
      rest();
    };
    button.addEventListener('pointerup', release);
    button.addEventListener('pointercancel', release);
    button.addEventListener('lostpointercapture', release);
    button.addEventListener('click', (event) => {
      // Letting go of a pull is not a press. A key's click has no `detail`, and always counts.
      if (pulled && event.detail) return;
      open.target = 1 - open.target;
      button.ariaPressed = String(open.target === 1);
      wake();
    });
  }
  return place;
}

const SWELL = { stiffness: 320, damping: 17 };

/** A pill of the Dock's glass. If it leads somewhere, it swells under the mouse and sinks when pressed. */
function pill(scene: MakoGlass, element: HTMLElement, animate: Animate) {
  const size = new Spring(1);
  const place = () => {
    element.style.transform = size.value === 1 ? '' : `scale(${size.value})`;
    // Measured with the transform on, so the glass and its label grow together.
    const shape = within(scene, element);
    scene.place(element, { ...shape, radius: shape.h / 2 });
  };
  if (!(element instanceof HTMLAnchorElement)) return place;

  const wake = animate((dt) => {
    if (still.matches) size.jump(1);
    else size.step(dt, SWELL);
    place();
    return !size.settled;
  });
  const swell = (target: number) => () => {
    size.target = target;
    wake();
  };
  const rest = swell(1);
  const over = swell(1.06);
  element.addEventListener('pointerenter', (event) => event.pointerType === 'mouse' && over());
  element.addEventListener('pointerdown', swell(0.94));
  element.addEventListener('pointerup', (event) => (event.pointerType === 'mouse' ? over : rest)());
  element.addEventListener('pointerleave', rest);
  element.addEventListener('pointercancel', rest);
  return place;
}
