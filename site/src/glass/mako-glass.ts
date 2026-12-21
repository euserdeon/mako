// <mako-glass>: a scene with Mako's Liquid Glass in it.
//
//   <mako-glass id="scene">
//     <div data-glass="clear">…</div>
//   </mako-glass>
//   scene.painter = (ctx, width, height, mode) => { …draw what is behind the glass… }
//
// Children marked `data-glass` become glass where they stand, with their CSS corner radius:
//   dock      the Dock's lens
//   clear     panels: Spotlight, Alt+Tab
//   standard  the frosted material of app menus
//   mark      Mako's face
//   text      the element's own line of text, cut from glass
//   tile      separate modules drawn as one surface: Control Center
//
// A browser does not let a shader see the HTML behind it, so glass refracts what `painter`
// draws. A frame is drawn only after `repaint`, `redraw`, `place` or a resize, only around the
// glass, and only while the scene is on screen.
import {
  DEFAULT_PROFILE,
  dockScale,
  dockUniforms,
  markUniforms,
  menuUniforms,
  textUniforms,
  type DockHover,
  type Face,
  type GlassProfile,
  type Mode,
  type Rect,
} from './params.ts';
import { cut, PAD } from './letters.ts';
import { Backdrop, GlassRenderer, type Kind, type Words } from './renderer.ts';

export type Painter = (ctx: CanvasRenderingContext2D, w: number, h: number, mode: Mode) => void;
/** A glass' place in its scene, in CSS pixels. */
export type Shape = Rect & {
  radius: number;
  lift?: number;
  /** On a `dock`: the light around its edge, turned (radians) and brighter than the app's. */
  light?: { turn: number; power: number };
};

const MAX_DPR = 2;

type Placed = Required<Omit<Shape, 'light'>>;
type Draw = { kind: Kind; uniforms: Float32Array; bounds: Rect; words?: Words };

export class MakoGlass extends HTMLElement {
  /** Frames of glass drawn on this page so far. */
  static frames = 0;

  private canvas = document.createElement('canvas');
  private ctx = this.canvas.getContext('2d', { alpha: false })!;
  private backdrop = document.createElement('canvas');
  private held = new Backdrop();
  private renderer: GlassRenderer | null = null;
  private placed = new Map<HTMLElement, Shape>();
  private hovers = new Map<HTMLElement, DockHover>();
  private faces = new Map<HTMLElement, Face>();
  private words = new Map<HTMLElement, Words>();
  private times = new Map<HTMLElement, number>();
  private recut = 0;
  private measured: Map<HTMLElement, Shape> | null = null;
  private dirty: Rect[] = [];
  private frame = 0;
  private stale = true;
  private visible = false;
  private width = 0;
  private height = 0;
  private dpr = 1;
  private cleanup: (() => void)[] = [];
  #painter: Painter = () => {};
  #profile: GlassProfile = DEFAULT_PROFILE;
  #mode: Mode = 'light';

  set painter(painter: Painter) {
    this.#painter = painter;
    this.repaint();
  }

  set profile(profile: GlassProfile) {
    this.#profile = profile;
    this.redraw();
  }

  set mode(mode: Mode) {
    if (mode === this.#mode) return;
    this.#mode = mode;
    this.repaint();
  }

  get mode() {
    return this.#mode;
  }

  connectedCallback() {
    this.canvas.setAttribute('aria-hidden', 'true');
    this.canvas.className = 'mako-glass-canvas';
    this.prepend(this.canvas);
    this.renderer = GlassRenderer.get();
    this.toggleAttribute('data-flat', !this.renderer);

    const resize = new ResizeObserver(() => this.resize());
    resize.observe(this);
    const seen = new IntersectionObserver(
      ([entry]) => {
        this.visible = entry.isIntersecting;
        if (this.visible && (this.stale || this.frame)) this.schedule();
      },
      { rootMargin: '160px' },
    );
    seen.observe(this);
    const restore = this.renderer?.onRestore(() => this.redraw());
    // Moving to a display with another scale changes the DPR without resizing the element.
    const rescale = () => this.resize();
    window.addEventListener('resize', rescale);
    this.cleanup = [
      () => resize.disconnect(),
      () => seen.disconnect(),
      () => window.removeEventListener('resize', rescale),
      () => restore?.(),
    ];
  }

  disconnectedCallback() {
    for (const stop of this.cleanup) stop();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    clearTimeout(this.recut);
    this.recut = 0;
    for (const words of this.words.values()) this.renderer?.drop(words);
    this.words.clear();
    this.renderer?.release(this.held);
    this.stale = true;
  }

  /** Draws the scene again, backdrop included. */
  repaint() {
    this.stale = true;
    this.redraw();
  }

  /** Draws the glass again, where its elements stand now. */
  redraw() {
    this.measured = null;
    this.schedule();
  }

  /** Puts `element`'s glass at `shape` without measuring the page, for animation. */
  place(element: HTMLElement, shape: Shape, hover?: DockHover) {
    this.placed.set(element, shape);
    if (hover) this.hovers.set(element, hover);
    this.schedule();
  }

  /** Puts Mako's face at `shape` with its eyes as given, in physical pixels. */
  pose(element: HTMLElement, shape: Shape, eyes: Face) {
    this.placed.set(element, shape);
    this.faces.set(element, eyes);
    this.schedule();
  }

  /** How long ago, in seconds, the words of a `text` element began to form. */
  form(element: HTMLElement, time: number) {
    this.times.set(element, time);
    this.schedule();
  }

  /** Draws now instead of on the next frame, from inside an animation's own frame. */
  flush() {
    if (!this.visible) return;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.render();
  }

  private resize() {
    const dpr = Math.min(window.devicePixelRatio || 1, MAX_DPR);
    const { width, height } = this.getBoundingClientRect();
    if (width === this.width && height === this.height && dpr === this.dpr) return;
    Object.assign(this, { width, height, dpr });
    this.repaint();
  }

  private schedule() {
    if (this.frame || !this.visible) {
      this.stale ||= !this.visible;
      return;
    }
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.render();
    });
  }

  private paintBackdrop() {
    const { backdrop, canvas, dpr } = this;
    const w = Math.max(Math.round(this.width * dpr), 1);
    const h = Math.max(Math.round(this.height * dpr), 1);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = backdrop.width = w;
      canvas.height = backdrop.height = h;
    }
    const ctx = backdrop.getContext('2d', { alpha: false })!;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.#painter(ctx, this.width, this.height, this.#mode);
    this.ctx.drawImage(backdrop, 0, 0);
    this.dirty = [];
  }

  private measure(): Map<HTMLElement, Shape> {
    const shapes = new Map<HTMLElement, Shape>();
    const origin = this.getBoundingClientRect();
    for (const element of this.querySelectorAll<HTMLElement>('[data-glass]')) {
      const box = element.getBoundingClientRect();
      if (!box.width || !box.height) continue;
      const radius = parseFloat(getComputedStyle(element).borderTopLeftRadius) || 0;
      shapes.set(element, {
        x: box.x - origin.x,
        y: box.y - origin.y,
        w: box.width,
        h: box.height,
        radius: Math.min(radius, box.width / 2, box.height / 2),
        lift: Number(element.dataset.lift ?? 0),
      });
    }
    return shapes;
  }

  private render() {
    if (!this.width || !this.height) return;
    const { renderer, dpr } = this;
    const repainted = this.stale;
    if (repainted) {
      this.paintBackdrop();
      this.stale = false;
    }
    for (const r of this.dirty) {
      this.ctx.drawImage(this.backdrop, r.x, r.y, r.w, r.h, r.x, r.y, r.w, r.h);
    }
    this.dirty = [];
    if (!renderer) return;

    this.measured ??= this.measure();
    const px = (s: Shape): Placed => ({
      x: s.x * dpr,
      y: s.y * dpr,
      w: s.w * dpr,
      h: s.h * dpr,
      radius: s.radius * dpr,
      lift: s.lift ?? 0,
    });
    const draws: Draw[] = [];
    const tiles: Placed[] = [];
    let under = 0;
    for (const [element, measured] of this.measured) {
      const shape = px(this.placed.get(element) ?? measured);
      if (shape.w <= 0) continue;
      if (element.dataset.glass === 'tile') {
        // They are drawn together, above what comes before the first of them.
        if (!tiles.length) under = draws.length;
        tiles.push(shape);
      } else if (element.dataset.glass === 'dock') {
        const scale = dockScale(shape.w / dpr, shape.h / dpr) * dpr;
        const hover = this.hovers.get(element);
        const uniforms = dockUniforms(shape, shape.radius, this.#mode, this.#profile, hover, scale);
        const light = this.placed.get(element)?.light;
        if (light) {
          const [x, y] = [uniforms[12], uniforms[13]];
          const [cos, sin] = [Math.cos(light.turn), Math.sin(light.turn)];
          uniforms.set([x * cos - y * sin, x * sin + y * cos, uniforms[14] * light.power], 12);
        }
        draws.push({
          kind: 'dock',
          uniforms,
          bounds: this.bounds([shape], 34 * scale),
        });
      } else if (element.dataset.glass === 'text') {
        const time = this.times.get(element) ?? Infinity;
        const draw = time > 0 && this.textDraw(element, measured, time);
        if (draw) draws.push(draw);
      } else if (element.dataset.glass === 'mark') {
        const eyes = this.faces.get(element);
        const { uniforms, scale } = markUniforms(shape, this.#mode, this.#profile, eyes);
        const stands = eyes?.map(({ x, y }) => ({ ...shape, x: shape.x + x, y: shape.y + y }));
        // An eye that swells reaches a little past its box.
        const pad = 30 * scale + shape.h * 0.2;
        draws.push({ kind: 'mark', uniforms, bounds: this.bounds(stands ?? [shape], pad) });
      } else {
        const standard = element.dataset.glass === 'standard';
        draws.push({
          kind: 'menu',
          uniforms: menuUniforms([shape], false, standard, this.#mode, this.#profile, dpr),
          bounds: this.bounds([shape], 34 * dpr),
        });
      }
    }
    if (tiles.length) {
      draws.splice(under, 0, {
        kind: 'menu',
        uniforms: menuUniforms(tiles, true, false, this.#mode, this.#profile, dpr),
        bounds: this.bounds(tiles, 34 * dpr),
      });
    }
    if (!draws.every(({ kind }) => renderer.ready(kind))) {
      // Still compiling on the GPU process: try again next frame.
      this.stale ||= repainted;
      this.schedule();
      return;
    }
    let upload = repainted;
    for (const { kind, uniforms, bounds, words } of draws) {
      if (bounds.w <= 0 || bounds.h <= 0) continue;
      const crop = this.crop(bounds);
      renderer.upload(this.held, this.backdrop, crop, upload);
      upload = false;
      if (words) renderer.use(words);
      renderer.draw(kind, uniforms, this.held, bounds);
      this.ctx.drawImage(
        renderer.canvas,
        0,
        renderer.canvas.height - bounds.h,
        bounds.w,
        bounds.h,
        bounds.x,
        bounds.y,
        bounds.w,
        bounds.h,
      );
      this.dirty.push(bounds);
    }
    MakoGlass.frames++;
  }

  private textDraw(element: HTMLElement, box: Shape, time: number): Draw | null {
    const { dpr } = this;
    const words = this.words.get(element) ?? this.cut(element);
    if (!words) return null;
    const { width, half } = words.letters;
    if (Math.abs(width - box.w) > 0.5 && !this.recut) {
      // Cutting is slow: while the page is being resized, the old letters stretch.
      this.recut = window.setTimeout(() => {
        this.recut = 0;
        if (this.cut(element)) this.redraw();
      }, 180);
    }
    const scale = (box.w / width) * dpr;
    const pad = PAD * scale;
    const rect = {
      x: box.x * dpr - pad,
      y: box.y * dpr - pad,
      w: box.w * dpr + pad * 2,
      h: box.h * dpr + pad * 2,
    };
    return {
      kind: 'text',
      uniforms: textUniforms(rect, half, Math.min(time, 9), this.#profile, scale, dpr),
      bounds: this.bounds([rect], 20 * dpr),
      words,
    };
  }

  private cut(element: HTMLElement): Words | null {
    const letters = cut(element, this.dpr);
    if (!letters) return null;
    const old = this.words.get(element);
    if (old) this.renderer?.drop(old);
    const words = { letters, texture: null, generation: -1 };
    this.words.set(element, words);
    return words;
  }

  /** Does the slow part of a `text` element ahead of time, so its first frame is like the rest. */
  async prepare(element: HTMLElement) {
    const { renderer } = this;
    if (!renderer || !this.cut(element)) return;
    while (!renderer.ready('text')) await new Promise((next) => setTimeout(next, 30));
    this.measured ??= this.measure();
    const box = this.measured.get(element);
    const draw = box && !this.stale ? this.textDraw(element, box, 9) : null;
    if (!draw?.words || draw.bounds.w <= 0 || draw.bounds.h <= 0) return;
    renderer.upload(this.held, this.backdrop, this.crop(draw.bounds), false);
    renderer.use(draw.words);
    renderer.draw('text', draw.uniforms, this.held, draw.bounds);
  }

  /** The part of the backdrop to keep on the GPU: all of it when several pieces share it. */
  private crop(bounds: Rect): Rect {
    if (this.measured && this.measured.size < 2) return this.grow(bounds);
    return { x: 0, y: 0, w: this.canvas.width, h: this.canvas.height };
  }

  /** `bounds` with room to move in, so a live Dock keeps using the same texture. */
  private grow(bounds: Rect): Rect {
    const held = this.held.crop;
    const inside =
      bounds.x >= held.x &&
      bounds.y >= held.y &&
      bounds.x + bounds.w <= held.x + held.w &&
      bounds.y + bounds.h <= held.y + held.h;
    if (inside) return held;
    const room = Math.round(160 * this.dpr);
    return this.clip(bounds.x - room, bounds.y - 8, bounds.w + room * 2, bounds.h + 16);
  }

  private bounds(shapes: Rect[], pad: number): Rect {
    const left = Math.min(...shapes.map((s) => s.x)) - pad;
    const top = Math.min(...shapes.map((s) => s.y)) - pad;
    const right = Math.max(...shapes.map((s) => s.x + s.w)) + pad;
    const bottom = Math.max(...shapes.map((s) => s.y + s.h)) + pad;
    return this.clip(left, top, right - left, bottom - top);
  }

  private clip(x: number, y: number, w: number, h: number): Rect {
    const left = Math.max(Math.floor(x), 0);
    const top = Math.max(Math.floor(y), 0);
    return {
      x: left,
      y: top,
      w: Math.min(Math.ceil(x + w), this.canvas.width) - left,
      h: Math.min(Math.ceil(y + h), this.canvas.height) - top,
    };
  }
}

customElements.define('mako-glass', MakoGlass);

declare global {
  interface HTMLElementTagNameMap {
    'mako-glass': MakoGlass;
  }
}
