import assert from 'node:assert/strict';
import { test } from 'node:test';
import { distances } from '../src/glass/letters.ts';

test('distances are negative inside a shape and grow away from it', () => {
  const w = 20;
  const alpha = new Uint8Array(w * w);
  for (let y = 5; y < 15; y++) for (let x = 5; x < 15; x++) alpha[y * w + x] = 255;
  const d = distances(alpha, w, w);
  const at = (x: number, y: number) => d[y * w + x];
  assert.equal(at(5, 10), -1);
  assert.equal(at(9, 10), -5);
  assert.equal(at(4, 10), 1);
  assert.equal(at(0, 10), 5);
  assert.ok(Math.abs(at(1, 1) - Math.hypot(4, 4)) < 1e-5);
});
