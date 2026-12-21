// A scene in which pieces of glass move by themselves: each one is a drop whose four edges are
// springs, so the edge that leads runs ahead and the rest of the drop catches up.
import type { MakoGlass } from '../src/glass/mako-glass.ts';
import type { Rect } from '../src/glass/params.ts';
import { Spring } from '../src/glass/spring.ts';
import { loop, within } from '../src/page/hero.ts';

const LEAD = { stiffness: 330, damping: 25 };
const TRAIL = { stiffness: 170, damping: 18 };

export const center = (r: Rect) => ({ x: r.x + r.w / 2, y: r.y + r.h / 2 });
/** A round drop in the middle of `r`. */
export const dot = (r: Rect, size: number): Rect => {
  const { x, y } = center(r);
  return { x: x - size / 2, y: y - size / 2, w: size, h: size };
};
export const grow = (r: Rect, by: number): Rect => ({
  x: r.x - by,
  y: r.y - by,
  w: r.w + by * 2,
  h: r.h + by * 2,
});

export class Blob {
  readonly element: HTMLElement;
  /** Where the page's layout puts it. */
  home: Rect = { x: 0, y: 0, w: 0, h: 0 };
  private scene: MakoGlass;
  private radius = 0;
  private points: boolean;
  private edges = [0, 0, 0, 0].map((at) => new Spring(at));
  private feel = [LEAD, LEAD, LEAD, LEAD];
  private to = () => this.home;

  constructor(scene: MakoGlass, element: HTMLElement) {
    this.scene = scene;
    this.element = element;
    this.points = element.matches('.drop, .knob');
  }

  get rect(): Rect {
    const [l, t, r, b] = this.edges.map((edge) => edge.value);
    return { x: l, y: t, w: Math.max(r - l, 0), h: Math.max(b - t, 0) };
  }

  get settled() {
    return this.edges.every((edge) => edge.settled);
  }

  measure() {
    this.home = within(this.scene, this.element);
    this.radius = parseFloat(getComputedStyle(this.element).borderTopLeftRadius) || 0;
  }

  /** Flows to a place, worked out again whenever the layout changes. */
  go(to: () => Rect) {
    this.to = to;
    const [l, t, r, b] = sides(to());
    const { x, y } = center(this.rect);
    const right = (l + r) / 2 >= x;
    const down = (t + b) / 2 >= y;
    this.feel = [right ? TRAIL : LEAD, down ? TRAIL : LEAD, right ? LEAD : TRAIL, down ? LEAD : TRAIL];
    [l, t, r, b].forEach((at, i) => (this.edges[i].target = at));
  }

  jump(to = this.to) {
    this.to = to;
    sides(to()).forEach((at, i) => this.edges[i].jump(at));
  }

  /** A knock: it squashes and rings. */
  knock(speed: number) {
    [-speed, speed, speed, -speed].forEach((by, i) => (this.edges[i].velocity += by));
  }

  step(dt: number) {
    this.edges.forEach((edge, i) => {
      edge.step(dt, this.feel[i]);
      // Nobody sees the last twentieth of a pixel.
      if (Math.abs(edge.target - edge.value) < 0.05 && Math.abs(edge.velocity) < 1) {
        edge.jump(edge.target);
      }
    });
  }

  draw() {
    const { rect, scene, element } = this;
    const radius = Math.min(this.radius, rect.w / 2, rect.h / 2);
    // What points at something is brighter, and its light turns as it goes.
    const light = this.points && { turn: (rect.x + rect.y) / 90, power: 3.2 };
    scene.place(element, { ...rect, radius, ...(light && { light }) });
  }
}

const sides = (r: Rect) => [r.x, r.y, r.x + r.w, r.y + r.h];

/** What happens, and when (seconds). */
export type Script = [at: number, act: () => void][];
export type Show = {
  /** Puts everything where the script finds it. */
  reset(): void;
  script: Script;
  /** Moves whatever is not a drop. Returns whether it goes on. */
  frame?(dt: number): boolean;
};

export class Stage {
  readonly scene: MakoGlass;
  readonly blobs: Blob[];
  private show!: Show;
  private clock = Infinity;
  private next = 0;
  readonly wake: () => void;

  constructor(scene: MakoGlass) {
    this.scene = scene;
    this.blobs = [...scene.querySelectorAll<HTMLElement>('[data-glass]')].map(
      (element) => new Blob(scene, element),
    );
    this.wake = loop(scene)((dt) => this.step(dt));
  }

  all<T extends Element = HTMLElement>(selector: string) {
    return [...this.scene.querySelectorAll<T>(selector)];
  }
  one<T extends Element = HTMLElement>(selector: string) {
    return this.scene.querySelector<T>(selector)!;
  }
  glass(selector: string) {
    return this.blobs.filter((blob) => blob.element.matches(selector));
  }
  /** One `em` of the scene, in pixels. */
  get em() {
    return parseFloat(getComputedStyle(this.one('.ui')).fontSize);
  }

  set(show: Show) {
    this.show = show;
    for (const blob of this.blobs) blob.measure();
    show.reset();
    show.frame?.(0);
    this.draw();
  }

  play() {
    this.show.reset();
    this.clock = 0;
    this.next = 0;
    this.wake();
  }

  private step(dt: number) {
    const { script } = this.show;
    this.clock += dt;
    while (this.next < script.length && script[this.next][0] <= this.clock) script[this.next++][1]();
    for (const blob of this.blobs) blob.step(dt);
    const goes = this.show.frame?.(dt) ?? false;
    this.draw();
    return goes || this.next < script.length || !this.blobs.every((blob) => blob.settled);
  }

  private draw() {
    for (const blob of this.blobs) blob.draw();
  }
}
