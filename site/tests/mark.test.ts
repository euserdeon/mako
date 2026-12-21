import assert from 'node:assert/strict';
import { test } from 'node:test';
import { DEFAULT_PROFILE, MARK, markUniforms } from '../src/glass/params.ts';

test("the face's bevel reaches the middle of the wink and no further", () => {
  const { uniforms, scale } = markUniforms(
    { x: 10, y: 20, w: MARK.w * 10, h: MARK.h * 10 },
    'dark',
    DEFAULT_PROFILE,
    [
      { x: 3, y: -2, open: 0.5, size: 0.9 },
      { x: 7, y: 1, open: 1, size: 1 },
    ],
  );
  assert.ok(Math.abs(uniforms[4] - 10) < 1e-4, 'ten pixels per logo unit');
  assert.ok(Math.abs(scale * DEFAULT_PROFILE.bevel - 29) < 1e-4);
  assert.deepEqual([...uniforms.slice(24, 28)], [3, -2, 7, 1]);
  assert.equal(uniforms[5], 0.5);
  assert.equal(uniforms[31], 1);
});
