// The building blocks of the laptops. Lengths are in centimetres; flat parts are built lying down,
// facing up, with the back of the laptop towards -z.
import {
  BufferGeometry,
  CanvasTexture,
  Float32BufferAttribute,
  Mesh,
  MeshStandardMaterial,
  PlaneGeometry,
  SRGBColorSpace,
  type Material,
} from 'three';
import { toCreasedNormals } from 'three/addons/utils/BufferGeometryUtils.js';

/** A rounded rectangle whose corners ease into the sides, as both makers cut theirs. */
function outline(w: number, d: number, radius: number, segments: number): [number, number][] {
  const r = Math.max(Math.min(radius, w / 2, d / 2), 0.001);
  const points: [number, number][] = [];
  const soft = (v: number) => Math.sign(v) * Math.abs(v) ** 0.84;
  for (let corner = 0; corner < 4; corner++) {
    const sx = corner === 0 || corner === 3 ? 1 : -1;
    const sz = corner < 2 ? 1 : -1;
    for (let i = 0; i <= segments; i++) {
      const angle = ((corner + i / segments) * Math.PI) / 2;
      points.push([
        sx * (w / 2 - r) + r * soft(Math.cos(angle)),
        sz * (d / 2 - r) + r * soft(Math.sin(angle)),
      ]);
    }
  }
  return points;
}

/** One step of a slab's edge, from the bottom up: how far in from the outline, and how high. */
export type Step = readonly [inset: number, y: number];

/** A slab with a rounded outline and any edge profile. */
export function slab(w: number, d: number, radius: number, edge: readonly Step[], segments = 10) {
  const position: number[] = [];
  const index: number[] = [];
  const rings = edge.map(([inset, y]) =>
    outline(w - inset * 2, d - inset * 2, radius - inset, segments).map(([x, z]) => [x, y, z]),
  );
  const n = rings[0].length;
  for (const ring of rings) for (const point of ring) position.push(...point);
  for (let ring = 0; ring < rings.length - 1; ring++) {
    for (let i = 0; i < n; i++) {
      const a = ring * n + i;
      const b = ring * n + ((i + 1) % n);
      index.push(a, a + n, b, b, a + n, b + n);
    }
  }
  const last = (rings.length - 1) * n;
  for (let i = 1; i < n - 1; i++) {
    index.push(0, i, i + 1);
    index.push(last, last + i + 1, last + i);
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute('position', new Float32BufferAttribute(position, 3));
  const uv = new Float32Array((position.length / 3) * 2);
  for (let i = 0; i < position.length / 3; i++) {
    uv[i * 2] = position[i * 3] / w + 0.5;
    uv[i * 2 + 1] = 0.5 - position[i * 3 + 2] / d;
  }
  geometry.setAttribute('uv', new Float32BufferAttribute(uv, 2));
  geometry.setIndex(index);
  return toCreasedNormals(geometry, 0.7);
}

/** An edge rounded by `bottom` below and `top` above. */
export function rounded(height: number, bottom: number, top: number, steps = 5): Step[] {
  const edge: Step[] = [];
  for (let i = 0; i <= steps; i++) {
    const angle = (i / steps) * (Math.PI / 2);
    edge.push([bottom * (1 - Math.sin(angle)), bottom * (1 - Math.cos(angle))]);
  }
  for (let i = 0; i <= steps; i++) {
    const angle = (i / steps) * (Math.PI / 2);
    edge.push([top * (1 - Math.cos(angle)), height - top * (1 - Math.sin(angle))]);
  }
  return edge;
}

/** A flat picture facing up. */
export function sheet(w: number, d: number, material: Material, x = 0, y = 0, z = 0) {
  const mesh = new Mesh(new PlaneGeometry(w, d).rotateX(-Math.PI / 2), material);
  mesh.position.set(x, y, z);
  return mesh;
}

export function drawn(w: number, h: number, draw: (ctx: CanvasRenderingContext2D) => void) {
  const canvas = document.createElement('canvas');
  canvas.width = Math.round(w);
  canvas.height = Math.round(h);
  draw(canvas.getContext('2d')!);
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  texture.anisotropy = 8;
  return texture;
}

/** A logo from its 24-unit path, cut out of polished metal `size` wide. */
export function logo(path: string, size: number, color: number, roughness = 0.16) {
  const mask = drawn(512, 512, (ctx) => {
    ctx.fillRect(0, 0, 512, 512);
    ctx.scale(512 / 24, 512 / 24);
    ctx.fillStyle = '#fff';
    ctx.fill(new Path2D(path));
  });
  const material = new MeshStandardMaterial({
    color,
    metalness: 1,
    roughness,
    alphaMap: mask,
    transparent: true,
    depthWrite: false,
  });
  return sheet(size, size, material);
}
