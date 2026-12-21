// One WebGL2 context for every piece of glass on the page. It draws only the region asked for;
// the caller copies that region out in the same task.
import frame from './shaders/frame.glsl?raw';
import dock from './shaders/dock.glsl?raw';
import menu from './shaders/menu.glsl?raw';
import mark from './shaders/mark.glsl?raw';
import text from './shaders/text.glsl?raw';
import type { Letters } from './letters.ts';
import { placeUniforms, type Rect } from './params.ts';

export type Kind = 'dock' | 'menu' | 'mark' | 'text';

const GLASS: Record<Kind, string> = {
  dock,
  menu,
  mark: dock.replace('//MARK', () => `#define MARK\n${mark}`),
  text: dock.replace('//MARK', () => `#define MARK\n${text}`),
};

const VERTEX = `#version 300 es
void main() {
    vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}`;

type Program = { program: WebGLProgram; uniforms: WebGLUniformLocation | null; linked: boolean };

/** A scene's backdrop on the GPU: the part of it that its glass can see. */
export class Backdrop {
  texture: WebGLTexture | null = null;
  crop: Rect = { x: 0, y: 0, w: 0, h: 0 };
  generation = -1;
}

/** A line of text on the GPU. */
export type Words = { letters: Letters; texture: WebGLTexture | null; generation: number };

export class GlassRenderer {
  readonly canvas = document.createElement('canvas');
  private gl: WebGL2RenderingContext;
  private programs = new Map<Kind, Program>();
  private parallel: KHR_parallel_shader_compile | null = null;
  private scratch = document.createElement('canvas');
  private generation = 0;
  private listeners = new Set<() => void>();
  private lost = false;

  /** Blurs areas instead of points. The recorder asks for it: it costs mipmaps on every upload. */
  static smooth = false;
  private static shared: GlassRenderer | null | undefined;

  /** The page's renderer, or `null` where WebGL2 is missing. */
  static get(): GlassRenderer | null {
    if (this.shared === undefined) {
      try {
        this.shared = new GlassRenderer();
      } catch {
        this.shared = null;
      }
    }
    return this.shared;
  }

  private constructor() {
    const gl = this.canvas.getContext('webgl2', {
      alpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      premultipliedAlpha: true,
      powerPreference: 'low-power',
    });
    if (!gl) throw new Error('WebGL2 is unavailable');
    this.gl = gl;
    this.setup();
    this.canvas.addEventListener('webglcontextlost', (event) => {
      event.preventDefault();
      this.lost = true;
    });
    this.canvas.addEventListener('webglcontextrestored', () => {
      this.lost = false;
      this.generation++;
      this.programs.clear();
      this.setup();
      for (const listener of this.listeners) listener();
    });
  }

  private setup() {
    const { gl } = this;
    this.parallel = gl.getExtension('KHR_parallel_shader_compile');
    gl.bindVertexArray(gl.createVertexArray());
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE);
    gl.clearColor(0, 0, 0, 0);
  }

  /** Calls `listener` when every scene has to draw again (the GPU was reset). */
  onRestore(listener: () => void) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private compile(kind: Kind): Program {
    const { gl } = this;
    const program = gl.createProgram();
    const source = frame
      .replace('//SMOOTH', GlassRenderer.smooth ? '#define SMOOTH' : '')
      .replace('//GLASS', () => GLASS[kind]);
    for (const [type, text] of [
      [gl.VERTEX_SHADER, VERTEX],
      [gl.FRAGMENT_SHADER, source],
    ] as const) {
      const shader = gl.createShader(type)!;
      gl.shaderSource(shader, text);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    const entry = { program, uniforms: null, linked: false };
    this.programs.set(kind, entry);
    return entry;
  }

  /** Starts compiling `kind` and says whether it can draw yet, without stalling the page. */
  ready(kind: Kind): boolean {
    if (this.lost) return false;
    const { gl, parallel } = this;
    const entry = this.programs.get(kind) ?? this.compile(kind);
    if (entry.linked) return true;
    if (parallel && !gl.getProgramParameter(entry.program, parallel.COMPLETION_STATUS_KHR)) {
      return false;
    }
    if (!gl.getProgramParameter(entry.program, gl.LINK_STATUS)) {
      if (gl.isContextLost()) return false;
      const logs = (gl.getAttachedShaders(entry.program) ?? []).map((s) => gl.getShaderInfoLog(s));
      throw new Error(`Glass shader failed: ${logs.join('\n')}`);
    }
    entry.uniforms = gl.getUniformLocation(entry.program, 'u[0]');
    const letters = gl.getUniformLocation(entry.program, 'letters');
    if (letters) {
      gl.useProgram(entry.program);
      gl.uniform1i(letters, 1);
    }
    entry.linked = true;
    return true;
  }

  /** Puts `crop` of `source` on the GPU, unless it is there already. */
  upload(backdrop: Backdrop, source: HTMLCanvasElement, crop: Rect, force: boolean) {
    const { gl, scratch } = this;
    const held = backdrop.crop;
    const inside =
      crop.x >= held.x &&
      crop.y >= held.y &&
      crop.x + crop.w <= held.x + held.w &&
      crop.y + crop.h <= held.y + held.h;
    if (backdrop.generation !== this.generation) {
      backdrop.texture = gl.createTexture();
      backdrop.generation = this.generation;
    } else if (inside && !force) {
      return;
    }
    scratch.width = crop.w;
    scratch.height = crop.h;
    const ctx = scratch.getContext('2d', { alpha: false })!;
    ctx.drawImage(source, -crop.x, -crop.y);
    gl.bindTexture(gl.TEXTURE_2D, backdrop.texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, scratch);
    for (const [name, value] of [
      [gl.TEXTURE_MIN_FILTER, GlassRenderer.smooth ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR],
      [gl.TEXTURE_MAG_FILTER, gl.LINEAR],
      [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE],
      [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE],
    ] as const) {
      gl.texParameteri(gl.TEXTURE_2D, name, value);
    }
    if (GlassRenderer.smooth) gl.generateMipmap(gl.TEXTURE_2D);
    backdrop.crop = { ...crop };
    // The copy's memory is not needed until the backdrop changes.
    scratch.width = scratch.height = 0;
  }

  /** Binds `words` for the next `draw`, putting them on the GPU the first time. */
  use(words: Words) {
    const { gl } = this;
    const { letters } = words;
    gl.activeTexture(gl.TEXTURE1);
    if (words.generation === this.generation) gl.bindTexture(gl.TEXTURE_2D, words.texture);
    else {
      words.texture = gl.createTexture();
      words.generation = this.generation;
      gl.bindTexture(gl.TEXTURE_2D, words.texture);
      gl.texImage2D(
        gl.TEXTURE_2D, 0, gl.RGBA16F, letters.w, letters.h, 0, gl.RGBA, gl.FLOAT, letters.field,
      );
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    }
    gl.activeTexture(gl.TEXTURE0);
  }

  drop(words: Words) {
    if (words.generation === this.generation) this.gl.deleteTexture(words.texture);
  }

  release(backdrop: Backdrop) {
    if (backdrop.generation === this.generation) this.gl.deleteTexture(backdrop.texture);
    backdrop.texture = null;
    backdrop.generation = -1;
    backdrop.crop = { x: 0, y: 0, w: 0, h: 0 };
  }

  /** Draws one glass over `view`; its pixels are the bottom-left `view.w` x `view.h` of `canvas`. */
  draw(kind: Kind, uniforms: Float32Array, backdrop: Backdrop, view: Rect) {
    const { gl, canvas } = this;
    if (canvas.width < view.w || canvas.height < view.h) {
      canvas.width = Math.max(canvas.width, view.w);
      canvas.height = Math.max(canvas.height, view.h);
    }
    const entry = this.programs.get(kind)!;
    placeUniforms(uniforms, backdrop.crop, view);
    gl.viewport(0, 0, view.w, view.h);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(entry.program);
    gl.bindTexture(gl.TEXTURE_2D, backdrop.texture);
    gl.uniform4fv(entry.uniforms, uniforms);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  /** The pixels `draw` just made, top row first (parity checks only). */
  read(view: Rect): Uint8Array {
    const { gl } = this;
    const row = view.w * 4;
    const raw = new Uint8Array(row * view.h);
    const out = new Uint8Array(raw.length);
    gl.readPixels(0, 0, view.w, view.h, gl.RGBA, gl.UNSIGNED_BYTE, raw);
    for (let y = 0; y < view.h; y++) {
      out.set(raw.subarray(y * row, (y + 1) * row), (view.h - 1 - y) * row);
    }
    return out;
  }
}
