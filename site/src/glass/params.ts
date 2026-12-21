// Glass settings and the shader uniforms they turn into. Every number here comes from the app:
// shell-core's `appearance.rs` and `theme.rs`, platform-windows' `dock_glass.rs`,
// `menu_glass_gpu.rs` and `menu_styler.rs`. Change them there first.

export type Mode = 'light' | 'dark';
export type Rect = { x: number; y: number; w: number; h: number };

/** `GlassProfile`: `null` tint and blur follow the theme's defaults. */
export type GlassProfile = {
  tint: number | null;
  blur: number | null;
  saturation: number;
  refraction: number;
  ior: number;
  bevel: number;
  dispersion: number;
  rim: number;
  shadow: number;
};

export const DEFAULT_PROFILE: GlassProfile = {
  tint: null,
  blur: null,
  saturation: 1,
  refraction: 1,
  ior: 1.52,
  bevel: 24,
  dispersion: 0.18,
  rim: 1,
  shadow: 1,
};

export const PRESETS = {
  tahoe: DEFAULT_PROFILE,
  crystal: { ...DEFAULT_PROFILE, tint: 0.03, blur: 0.2, refraction: 1.12, dispersion: 0.08 },
  frosted: {
    ...DEFAULT_PROFILE,
    tint: 0.48,
    blur: 2.8,
    saturation: 0.77,
    refraction: 0.58,
    dispersion: 0.04,
    rim: 0.72,
  },
  wetIce: {
    ...DEFAULT_PROFILE,
    tint: 0.14,
    blur: 0.55,
    saturation: 1.22,
    refraction: 1.45,
    ior: 1.63,
    bevel: 30,
    dispersion: 0.28,
    rim: 1.42,
    shadow: 1.19,
  },
} satisfies Record<string, GlassProfile>;
export type Preset = keyof typeof PRESETS;

/** `GlassParameter::ALL` with its limits, in the order Settings shows them. */
export const PARAMETERS = [
  { key: 'tint', min: 0, max: 1 },
  { key: 'blur', min: 0, max: 3 },
  { key: 'saturation', min: 0, max: 1.6 },
  { key: 'refraction', min: 0, max: 1.6 },
  { key: 'bevel', min: 8, max: 36 },
  { key: 'dispersion', min: 0, max: 0.4 },
  { key: 'rim', min: 0, max: 1.6 },
  { key: 'shadow', min: 0, max: 1.6 },
] as const;
export type Parameter = (typeof PARAMETERS)[number]['key'];

const DEFAULT_TINT = { light: 0.12, dark: 0.055 };
const NOMINAL_BLUR = { light: 1.2, dark: 0.78 };
const SPECULAR = { light: 0.34, dark: 0.3 };
const SHADOW = { light: 0.3, dark: 0.42 };

export const tintOf = (profile: GlassProfile, mode: Mode) => profile.tint ?? DEFAULT_TINT[mode];

export function blurOf(profile: GlassProfile, mode: Mode): number {
  if (profile.blur !== null) return profile.blur;
  const base = DEFAULT_TINT[mode];
  const nominal = NOMINAL_BLUR[mode];
  const tint = tintOf(profile, mode);
  return tint <= base
    ? (nominal * tint) / base
    : nominal + ((3 - nominal) * (tint - base)) / (1 - base);
}

export function parameterValue(profile: GlassProfile, key: Parameter, mode: Mode): number {
  if (key === 'tint') return tintOf(profile, mode);
  if (key === 'blur') return blurOf(profile, mode);
  return profile[key];
}

/** The Dock's optics scale with the pill's height, in physical pixels. */
export const dockScale = (w: number, h: number) =>
  Math.min(Math.max(Math.min(w, h) / 60, 0.75), 2.5);

export type DockHover = readonly [x: number, y: number, amount: number, speed: number];
const NO_HOVER: DockHover = [0, 0, 0, 0];

export const DOCK_UNIFORMS = 9;
export const MENU_UNIFORMS = 35;
export const MAX_TILES = 12;

/** `GpuDockGlass::present_scene`, laid out for `dock.glsl`. `crop` and `view` are set to draw. */
export function dockUniforms(
  rect: Rect,
  radius: number,
  mode: Mode,
  profile: GlassProfile,
  hover: DockHover = NO_HOVER,
  scale = dockScale(rect.w, rect.h),
): Float32Array {
  const u = new Float32Array(DOCK_UNIFORMS * 4);
  const dark = mode === 'dark';
  const level = tintOf(profile, mode);
  const neutral = dark ? 0.055 : 0.97;
  u.set([rect.x + rect.w / 2, rect.y + rect.h / 2, rect.w / 2, rect.h / 2], 0);
  u.set([radius, 1, scale, 30 * scale * profile.refraction], 4);
  u.set([profile.ior, profile.dispersion, blurOf(profile, mode) * scale, level], 8);
  u.set([-0.6, -0.8, SPECULAR[mode] * profile.rim * 2.75, SHADOW[mode] * profile.shadow], 12);
  u.set([neutral, neutral, neutral, dark ? 0 : 0.045 * Math.min(level / DEFAULT_TINT.light, 1)], 16);
  u.set(hover, 24);
  u.set([profile.bevel, profile.saturation, dark ? 1 : 0, 0], 28);
  return u;
}

/** Width and height of the face in `mark.glsl`, in the logo's units. */
export const MARK = { w: 43.1, h: 16.8 };

/** One of the face's eyes: how far it is pulled (pixels), open (1) or winking (0), and its size. */
export type Eye = { x: number; y: number; open: number; size: number };
export type Face = readonly [Eye, Eye];
export const FACE: Face = [
  { x: 0, y: 0, open: 1, size: 1 },
  { x: 0, y: 0, open: 0, size: 1 },
];

/** Mako's face in the Dock's glass, `rect.w` wide. */
export function markUniforms(
  rect: Rect,
  mode: Mode,
  profile: GlassProfile,
  [a, b]: Face = FACE,
): { uniforms: Float32Array; scale: number } {
  const unit = rect.w / MARK.w;
  // The bevel just reaches the middle of the wink, the thinnest part.
  const scale = (2.9 * unit) / profile.bevel;
  const uniforms = dockUniforms(rect, unit, mode, profile, [a.x, a.y, b.x, b.y], scale);
  uniforms.set([a.size, b.size], 2);
  uniforms[5] = a.open;
  uniforms[31] = b.open;
  // A face this size needs a firmer edge than a Dock to read as one.
  uniforms[14] *= 1.6;
  return { uniforms, scale };
}

/**
 * Words in the Dock's glass. `half` is half a stroke's width, `time` how long they have formed,
 * and `scale` the physical pixels in one unit of their outline.
 */
export function textUniforms(
  rect: Rect,
  half: number,
  time: number,
  profile: GlassProfile,
  scale: number,
  dpr: number,
): Float32Array {
  // Strokes are far narrower than a Dock: the bevel takes all of one, and bends more for its size.
  const uniforms = dockUniforms(rect, half * scale, 'dark', profile, NO_HOVER, dpr);
  uniforms[5] = time;
  uniforms[7] = half * scale * 4 * profile.refraction;
  uniforms[10] *= 0.4;
  uniforms[11] = 0.5;
  uniforms[14] *= 3.6;
  // Lighter than a Dock, since it has to be read.
  uniforms.set([0.96, 0.98, 1], 16);
  uniforms[29] *= 1.35;
  uniforms[24] = scale;
  uniforms[28] = (half * scale) / dpr;
  return uniforms;
}

export type Tile = Rect & { radius: number; lift: number };

/**
 * `MenuMaterial::new` for glass at rest, laid out for `menu.glsl`. `standard` is the frosted
 * material of app menus; without it, the Dock's clear one. Several tiles are separate modules.
 */
export function menuUniforms(
  tiles: readonly Tile[],
  tiled: boolean,
  standard: boolean,
  mode: Mode,
  profile: GlassProfile,
  scale: number,
): Float32Array {
  const u = new Float32Array(MENU_UNIFORMS * 4);
  const dark = mode === 'dark';
  const first = tiles[0] ?? { x: 0, y: 0, w: 0, h: 0, radius: 0, lift: 0 };
  const shape = (t: Tile) => [t.x + t.w / 2, t.y + t.h / 2, t.w / 2, t.h / 2];
  const strength =
    (dark ? 0.07 : 0.08) + (tintOf(profile, mode) - DEFAULT_TINT[mode]) * 0.55;
  const key = -Math.SQRT1_2;
  u.set(shape(first), 0);
  u.set([scale, first.radius, blurOf(profile, mode) / NOMINAL_BLUR[mode], dark ? 1 : 0], 4);
  u.set([key, key, 0, 0], 8);
  u.set(dark ? [0.045, 0.048, 0.052] : [0.96, 0.985, 1], 12);
  u[15] = Math.min(Math.max(strength, 0), 1);
  u.set(
    [
      profile.ior + 0.02,
      profile.refraction,
      profile.bevel * (28 / 24),
      profile.dispersion * (0.28 / 0.18),
    ],
    20,
  );
  u.set([profile.saturation, profile.rim, profile.shadow, standard ? 1 : 0], 24);
  if (tiled) {
    const used = tiles.slice(0, MAX_TILES);
    u[28] = used.length;
    used.forEach((tile, i) => {
      u.set(shape(tile), (11 + i) * 4);
      u.set([Math.min(tile.radius, tile.w / 2, tile.h / 2), tile.lift], (23 + i) * 4);
    });
  }
  return u;
}

/** Writes where the backdrop texture and the drawn region sit, in scene pixels. */
export function placeUniforms(u: Float32Array, crop: Rect, view: Rect) {
  const dock = u.length === DOCK_UNIFORMS * 4;
  u.set([crop.x, crop.y, crop.w, crop.h], dock ? 20 : 16);
  u.set([view.x, view.y, view.h, 0], 32);
}
