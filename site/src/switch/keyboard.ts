// The two keyboards. Each row lists its keys as `label` or `label:width`, in key pitches.
import { Group, Mesh, MeshStandardMaterial, type BufferGeometry } from 'three';
import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';
import { drawn, rounded, sheet, slab } from './parts.ts';

export type Keys = {
  rows: string[];
  /** A row's depth, in centimetres. */
  depths: number[];
  width: number;
  gap: number;
  radius: number;
  color: number;
  legend: string;
};

export const MAC_KEYS: Keys = {
  rows: [
    'esc:1.5 F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 ◦',
    '` 1 2 3 4 5 6 7 8 9 0 - = delete:1.5',
    'tab:1.5 Q W E R T Y U I O P [ ] \\',
    'caps:1.75 A S D F G H J K L ; \' return:1.75',
    'shift:2.25 Z X C V B N M , . / shift:2.25',
    'fn ⌃ ⌥ ⌘:1.25 _:5 ⌘:1.25 ⌥ ◂ ▴▾ ▸',
  ],
  depths: [1.86, 1.86, 1.86, 1.86, 1.86, 1.86],
  width: 27.5,
  gap: 0.24,
  radius: 0.2,
  color: 0x0c0c0e,
  legend: 'rgb(240 242 245 / 0.86)',
};

export const ACER_KEYS: Keys = {
  rows: [
    'Esc F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 PrtSc Del ⏻',
    '` 1 2 3 4 5 6 7 8 9 0 - = Backspace:1.5',
    'Tab:1.5 Q W E R T Y U I O P [ ] \\',
    'Caps:1.75 A S D F G H J K L ; \' Enter:1.75',
    'Shift:2.25 Z X C V B N M , . / Shift:2.25',
    'Ctrl:1.25 Fn ⊞ Alt _:5.25 Alt Ctrl ◂ ▴▾ ▸',
  ],
  depths: [1.2, 1.84, 1.84, 1.84, 1.84, 1.84],
  width: 27.2,
  gap: 0.3,
  radius: 0.14,
  color: 0x1b2129,
  legend: 'rgb(226 234 242 / 0.9)',
};

/** The keyboard, its back left corner at the origin and the keys standing `height` tall. */
export function keyboard(keys: Keys, height: number) {
  const caps: BufferGeometry[] = [];
  const legends: { label: string; x: number; z: number; w: number; d: number }[] = [];
  const add = (label: string, x: number, z: number, w: number, d: number) => {
    const cap = slab(
      w - keys.gap,
      d - keys.gap,
      keys.radius,
      rounded(height, 0.01, 0.05, 2),
      3,
    );
    caps.push(cap.translate(x + w / 2, 0, z + d / 2));
    if (label !== '_') legends.push({ label, x, z, w, d });
  };
  let z = 0;
  keys.rows.forEach((row, at) => {
    const depth = keys.depths[at];
    const parsed = row.split(' ').map((key) => {
      const [, label, width] = /^(.+?)(?::([\d.]+))?$/.exec(key)!;
      return { label, units: Number(width ?? 1) };
    });
    const unit = keys.width / parsed.reduce((sum, key) => sum + key.units, 0);
    let x = 0;
    for (const { label, units } of parsed) {
      const w = units * unit;
      if (label === '▴▾') {
        add('▴', x, z, w, depth / 2 + keys.gap / 4);
        add('▾', x, z + depth / 2 - keys.gap / 4, w, depth / 2 + keys.gap / 4);
      } else if (label === '◂' || label === '▸') {
        add(label, x, z + depth / 2 - keys.gap / 4, w, depth / 2 + keys.gap / 4);
      } else add(label, x, z, w, depth);
      x += w;
    }
    z += depth;
  });

  const group = new Group();
  group.add(
    new Mesh(
      mergeGeometries(caps),
      new MeshStandardMaterial({
        color: keys.color,
        roughness: 0.7,
        metalness: 0,
        envMapIntensity: 0.4,
      }),
    ),
  );
  const px = 64;
  const print = drawn(keys.width * px, z * px, (ctx) => {
    ctx.fillStyle = keys.legend;
    ctx.textBaseline = 'middle';
    for (const { label, x, z, w, d } of legends) {
      const word = label.length > 1;
      const wide = word && w > 2.2;
      ctx.font = `${word ? 400 : 500} ${(word ? 0.36 : 0.62) * px}px system-ui, sans-serif`;
      const right = wide && x > keys.width / 2;
      ctx.textAlign = wide ? (right ? 'right' : 'left') : 'center';
      const inset = keys.gap / 2 + 0.22;
      const at = wide ? (right ? x + w - inset : x + inset) : x + w / 2;
      ctx.fillText(label, at * px, (wide ? z + d - inset - 0.14 : z + d / 2) * px);
    }
  });
  const ink = new MeshStandardMaterial({ map: print, transparent: true, depthWrite: false, roughness: 1 });
  // The letters are lit from below on both, so they stay readable in the dark.
  ink.emissiveMap = print;
  ink.emissive.set(0xffffff);
  ink.emissiveIntensity = 0.45;
  group.add(sheet(keys.width, z, ink, keys.width / 2, height + 0.012, z / 2));
  return { group, depth: z };
}
