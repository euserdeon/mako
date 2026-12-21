// The two laptops, to their real measures in centimetres: a 14-inch MacBook Pro in silver and an
// Acer Swift in steel grey. The base rests at y = 0 and the screen faces +z.
import {
  AdditiveBlending,
  CylinderGeometry,
  Group,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  type Material,
  type Texture,
} from 'three';
import { ACER_KEYS, keyboard, MAC_KEYS, type Keys } from './keyboard.ts';
import { APPLE, ACER } from './logos.ts';
import { drawn, logo, rounded, sheet, slab } from './parts.ts';

export const SILVER = 0xc3c6ca;
export const STEEL = 0x55606e;

export type Laptop = {
  group: Group;
  /** Turns at the hinge: 0 is closed, 1 open. */
  open(amount: number): void;
  /** The metal of the whole body. */
  metal: MeshStandardMaterial;
  /** The maker's logo on the back of the lid. */
  badge: MeshStandardMaterial;
  screen: MeshBasicMaterial;
  /** The lid's inner side, lying down: add what sits around the panel here. */
  face: Group;
};

type Spec = {
  width: number;
  depth: number;
  height: number;
  radius: number;
  metal: number;
  /** How round the base is below and above. */
  edge: [bottom: number, top: number];
  lid: { height: number; thickness: number; bezel: number };
  /** The lit panel: its size and how far its centre is above the lid's lower edge. */
  panel: { w: number; h: number; y: number };
  picture: Texture;
  badge: { path: string; size: number; color: number; y: number };
  keys: Keys;
  /** Where the keyboard starts, from the back, and what it sits in. */
  keysAt: number;
  well: { margin: number; color: number; metalness: number };
  pad: { w: number; d: number; z: number; rim: number };
  hinge: { width: number; radius: number; color: number };
};

const black = (roughness: number) =>
  new MeshStandardMaterial({ color: 0x020203, roughness, metalness: 0, envMapIntensity: 0.25 });

function build(spec: Spec): Laptop {
  const { width, depth, height, lid, panel, pad } = spec;
  const group = new Group();
  const metal = new MeshStandardMaterial({ color: spec.metal, metalness: 1, roughness: 0.36 });

  const base = new Mesh(
    slab(width, depth, spec.radius, rounded(height, ...spec.edge), 14),
    metal,
  );
  group.add(base);
  for (const x of [-1, 1]) {
    for (const z of [-1, 1]) {
      const foot = new Mesh(new CylinderGeometry(0.7, 0.65, 0.12, 24), black(0.9));
      foot.position.set(x * (width / 2 - 2.6), -0.06, z * (depth / 2 - 2.4));
      group.add(foot);
    }
  }

  // Keyboard, in its well.
  const { group: keys, depth: keysDepth } = keyboard(spec.keys, 0.07);
  const back = -depth / 2 + spec.keysAt;
  const wellMaterial = new MeshStandardMaterial({
    color: spec.well.color,
    metalness: spec.well.metalness,
    roughness: 0.6,
  });
  const well = new Mesh(
    slab(
      spec.keys.width + spec.well.margin * 2,
      keysDepth + spec.well.margin * 2,
      spec.keys.radius + spec.well.margin,
      [
        [0, 0],
        [0, 0.008],
      ],
    ),
    wellMaterial,
  );
  well.position.set(0, height - 0.002, back + keysDepth / 2);
  keys.position.set(-spec.keys.width / 2, height + 0.004, back);
  group.add(well, keys);

  // Trackpad: a dark seam (or a bright cut edge) around a smoother plate.
  const rim = new Mesh(
    slab(pad.w + 0.07, pad.d + 0.07, 0.5, [
      [0, 0],
      [0, 0.004],
    ]),
    new MeshStandardMaterial({ color: pad.rim, metalness: 1, roughness: 0.25 }),
  );
  const plate = new Mesh(
    slab(pad.w, pad.d, 0.47, [
      [0, 0],
      [0, 0.009],
    ]),
    metal,
  );
  rim.position.set(0, height, pad.z);
  plate.position.set(0, height, pad.z);
  group.add(rim, plate);

  // The lid is built lying on its back, then stood up at the hinge.
  const hinge = new Group();
  hinge.position.set(0, height + 0.02, -depth / 2 + 0.55);
  group.add(hinge);
  const barrel = new Mesh(
    new CylinderGeometry(spec.hinge.radius, spec.hinge.radius, spec.hinge.width, 24).rotateZ(
      Math.PI / 2,
    ),
    new MeshStandardMaterial({ color: spec.hinge.color, metalness: 0.6, roughness: 0.45 }),
  );
  hinge.add(barrel);
  const face = new Group();
  face.rotation.x = Math.PI / 2;
  face.position.y = lid.height / 2 + 0.12;
  hinge.add(face);
  const shell = new Mesh(
    slab(width, lid.height, spec.radius, rounded(lid.thickness, 0.16, 0.03), 14),
    metal,
  );
  shell.position.y = -lid.thickness;
  const glass = new Mesh(
    slab(width - lid.bezel, lid.height - lid.bezel, spec.radius - lid.bezel / 2, [
      [0, 0],
      [0.01, 0.02],
    ]),
    black(0.3),
  );
  const screen = new MeshBasicMaterial({ map: spec.picture, toneMapped: false });
  const lit = sheet(panel.w, panel.h, screen, 0, 0.026, lid.height / 2 - panel.y);
  // What the room leaves on the glass, over the picture.
  const shine = new Mesh(
    glass.geometry,
    new MeshStandardMaterial({
      color: 0,
      roughness: 0.12,
      transparent: true,
      blending: AdditiveBlending,
      depthWrite: false,
      envMapIntensity: 0.14,
    }),
  );
  shine.position.y = 0.012;
  const badge = logo(spec.badge.path, spec.badge.size, spec.badge.color);
  badge.rotation.z = Math.PI;
  badge.position.set(0, -lid.thickness - 0.006, lid.height / 2 - spec.badge.y);
  face.add(shell, glass, lit, shine, badge);

  return {
    group,
    open(amount) {
      hinge.rotation.x = Math.PI / 2 - amount * ((Math.PI / 180) * 110);
    },
    metal,
    badge: badge.material as MeshStandardMaterial,
    screen,
    face,
  };
}

/** A hole in the side of a base: `side` is -1 for the left. */
function port(side: number, half: number, y: number, z: number, w: number, h: number) {
  const hole = new Mesh(
    slab(w, h, h / 2, [
      [0, 0],
      [0, 0.02],
    ]),
    black(0.5),
  );
  hole.rotation.z = (-side * Math.PI) / 2;
  hole.rotation.order = 'ZYX';
  hole.rotation.y = Math.PI / 2;
  hole.position.set(side * (half - 0.005), y, z);
  return hole;
}

function dots(w: number, d: number, pitch: number, size: number): Material {
  const px = 60;
  return new MeshStandardMaterial({
    color: 0x08090a,
    roughness: 1,
    transparent: true,
    depthWrite: false,
    alphaMap: drawn(w * px, d * px, (ctx) => {
      ctx.fillRect(0, 0, w * px, d * px);
      ctx.fillStyle = '#fff';
      for (let row = 0; row * pitch < d; row++) {
        for (let x = (row % 2 ? 1 : 0.5) * pitch; x < w; x += pitch) {
          ctx.beginPath();
          ctx.arc(x * px, (row + 0.5) * pitch * px, size * px, 0, Math.PI * 2);
          ctx.fill();
        }
      }
    }),
  });
}

/** The MacBook's panel: round upper corners, and the notch in the middle of the menu bar. */
function macPicture(image: ImageBitmap) {
  const { width: w, height: h } = image;
  return drawn(w, h, (ctx) => {
    ctx.fillStyle = '#000';
    ctx.fillRect(0, 0, w, h);
    const r = w * 0.0125;
    ctx.save();
    ctx.beginPath();
    ctx.roundRect(0, 0, w, h, [r * 1.5, r * 1.5, r * 0.4, r * 0.4]);
    ctx.clip();
    ctx.drawImage(image, 0, 0);
    ctx.restore();
    const notch = w * 0.122;
    const tall = h * 0.0325;
    const left = (w - notch) / 2;
    const flare = r * 0.35;
    ctx.beginPath();
    ctx.moveTo(left - flare, 0);
    ctx.quadraticCurveTo(left, 0, left, flare);
    ctx.lineTo(left, tall - r * 0.55);
    ctx.quadraticCurveTo(left, tall, left + r * 0.55, tall);
    ctx.lineTo(left + notch - r * 0.55, tall);
    ctx.quadraticCurveTo(left + notch, tall, left + notch, tall - r * 0.55);
    ctx.lineTo(left + notch, flare);
    ctx.quadraticCurveTo(left + notch, 0, left + notch + flare, 0);
    ctx.fill();
    lens(ctx, w / 2, tall * 0.48, tall * 0.2);
  });
}

function lens(ctx: CanvasRenderingContext2D, x: number, y: number, r: number) {
  const glass = ctx.createRadialGradient(x - r * 0.3, y - r * 0.3, 0, x, y, r);
  glass.addColorStop(0, '#39496b');
  glass.addColorStop(0.5, '#141a28');
  glass.addColorStop(1, '#0a0b0e');
  ctx.fillStyle = glass;
  ctx.beginPath();
  ctx.arc(x, y, r, 0, Math.PI * 2);
  ctx.fill();
}

export function macbook(image: ImageBitmap): Laptop {
  const width = 31.26;
  const depth = 22.12;
  const height = 1.06;
  const mac = build({
    width,
    depth,
    height,
    radius: 1.25,
    metal: SILVER,
    edge: [0.42, 0.04],
    lid: { height: 21.5, thickness: 0.42, bezel: 0.1 },
    panel: { w: 30.24, h: 19.64, y: 21.5 - 0.47 - 19.64 / 2 },
    picture: macPicture(image),
    badge: { path: APPLE, size: 4.9, color: 0x8f9499, y: 11.2 },
    keys: MAC_KEYS,
    keysAt: 1.95,
    well: { margin: 0.12, color: 0x08080a, metalness: 0 },
    pad: { w: 13, d: 7.9, z: depth / 2 - 0.4 - 7.9 / 2, rim: 0x55585c },
    hinge: { width: 25.5, radius: 0.3, color: 0x17181a },
  });
  const holes = dots(1.1, 11, 0.105, 0.026);
  for (const side of [-1, 1]) {
    mac.group.add(sheet(1.1, 11, holes, side * 14.72, height + 0.003, -depth / 2 + 1.95 + 5.58));
  }
  // The scoop that lets a finger under the lid.
  const scoop = new Mesh(
    slab(3.3, 0.24, 0.12, [
      [0, 0],
      [0, 0.02],
    ]),
    new MeshStandardMaterial({ color: 0x6b6e72, metalness: 1, roughness: 0.5 }),
  );
  scoop.rotation.x = Math.PI / 2;
  scoop.position.set(0, height - 0.15, depth / 2 - 0.012);
  const left = [
    port(-1, width / 2, 0.62, -8.6, 1.5, 0.3),
    port(-1, width / 2, 0.62, -6.3, 0.9, 0.3),
    port(-1, width / 2, 0.62, -4.6, 0.9, 0.3),
    port(-1, width / 2, 0.62, -3.1, 0.38, 0.38),
  ];
  const right = [
    port(1, width / 2, 0.62, -8.4, 1.45, 0.48),
    port(1, width / 2, 0.62, -6.2, 0.9, 0.3),
    port(1, width / 2, 0.62, -3.6, 2.4, 0.2),
  ];
  mac.group.add(scoop, ...left, ...right);
  return mac;
}

export function acer(image: ImageBitmap): Laptop {
  const width = 32.28;
  const depth = 21.9;
  const height = 1.14;
  const lidHeight = 21.1;
  const { width: w, height: h } = image;
  const swift = build({
    width,
    depth,
    height,
    radius: 0.85,
    metal: STEEL,
    edge: [0.3, 0.08],
    lid: { height: lidHeight, thickness: 0.5, bezel: 0.16 },
    panel: { w: 30.94, h: 17.4, y: lidHeight - 0.95 - 17.4 / 2 },
    picture: drawn(w, h, (ctx) => ctx.drawImage(image, 0, 0)),
    badge: { path: ACER, size: 6.4, color: 0xd5dae0, y: 11.6 },
    keys: ACER_KEYS,
    keysAt: 2.5,
    well: { margin: 0.22, color: 0x3a434e, metalness: 0.9 },
    pad: { w: 10.6, d: 6.7, z: depth / 2 - 0.75 - 6.7 / 2, rim: 0xc9d4df },
    hinge: { width: 22.5, radius: 0.42, color: 0x2a313a },
  });
  // On the plastic around the panel: the maker's name below, the webcam above.
  const name = logo(ACER, 2.5, 0xb9c1ca, 0.4);
  name.position.set(0, 0.034, lidHeight / 2 - 1.3);
  const camera = sheet(
    0.34,
    0.34,
    new MeshBasicMaterial({
      map: drawn(64, 64, (ctx) => {
        ctx.fillStyle = '#050506';
        ctx.fillRect(0, 0, 64, 64);
        lens(ctx, 32, 32, 26);
      }),
    }),
    0,
    0.034,
    -lidHeight / 2 + 0.52,
  );
  swift.face.add(name, camera);
  const reader = new Mesh(
    slab(2, 1.05, 0.2, [
      [0, 0],
      [0, 0.01],
    ]),
    new MeshStandardMaterial({ color: 0x3c4550, metalness: 0.9, roughness: 0.25 }),
  );
  reader.position.set(width / 2 - 3.6, height, 4.2);
  swift.group.add(
    reader,
    port(-1, width / 2, 0.66, -8.4, 0.5, 0.5),
    port(-1, width / 2, 0.66, -6.4, 1.45, 0.48),
    port(-1, width / 2, 0.66, -4.2, 1.35, 0.52),
    port(-1, width / 2, 0.66, -2.3, 0.9, 0.3),
    port(1, width / 2, 0.66, -5.2, 1.35, 0.52),
    port(1, width / 2, 0.66, -3.3, 0.38, 0.38),
  );
  return swift;
}
