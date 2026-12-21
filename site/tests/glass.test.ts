import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  blurOf,
  DEFAULT_PROFILE,
  dockScale,
  dockUniforms,
  MAX_TILES,
  menuUniforms,
  PRESETS,
} from '../src/glass/params.ts';
import { Spring } from '../src/glass/spring.ts';

const near = (actual: number, expected: number) =>
  assert.ok(Math.abs(actual - expected) < 1e-4, `${actual} is not ${expected}`);

test('tint drives blur as in DockTheme::gpu_blur_dips', () => {
  near(blurOf(DEFAULT_PROFILE, 'light'), 1.2);
  near(blurOf(DEFAULT_PROFILE, 'dark'), 0.78);
  near(blurOf({ ...DEFAULT_PROFILE, tint: 0 }, 'light'), 0);
  near(blurOf({ ...DEFAULT_PROFILE, tint: 1 }, 'dark'), 3);
  near(blurOf(PRESETS.frosted, 'light'), 2.8);
});

test('the Dock scale is clamped as in present_scene', () => {
  near(dockScale(520, 66), 1.1);
  near(dockScale(520, 10), 0.75);
  near(dockScale(900, 900), 2.5);
});

test('Dock uniforms match present_scene', () => {
  const u = dockUniforms({ x: 60, y: 170, w: 520, h: 66 }, 31, 'light', DEFAULT_PROFILE);
  [320, 203, 260, 33, 31, 1, 1.1, 33].forEach((v, i) => near(u[i], v));
  near(u[14], 0.34 * 2.75);
  near(u[19], 0.045);
});

test('more tiles than the shader holds are dropped', () => {
  const tiles = Array.from({ length: 20 }, () => ({ x: 0, y: 0, w: 9, h: 9, radius: 50, lift: 0 }));
  const u = menuUniforms(tiles, true, false, 'dark', DEFAULT_PROFILE, 1);
  assert.equal(u[28], MAX_TILES);
  near(u[23 * 4], 4.5);
});

test('a spring comes to rest exactly on its target', () => {
  const spring = new Spring(0);
  spring.target = 1;
  let frames = 0;
  while (!spring.settled && frames < 600) {
    spring.step(1 / 60, { stiffness: 660, damping: 35 });
    frames++;
  }
  assert.equal(spring.value, 1);
  assert.ok(frames < 60, `took ${frames} frames`);
});
