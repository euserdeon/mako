import assert from 'node:assert/strict';
import { test } from 'node:test';
import { END, poseAt, TURN } from '../src/switch/timeline.ts';

test('the laptop opens before it turns, then makes one whole turn', () => {
  assert.equal(poseAt(0).open, 0);
  const rest = poseAt(1.4);
  assert.ok(Math.abs(rest.open - 1) < 0.03);
  assert.ok(Math.abs(poseAt(END).yaw - rest.yaw - TURN) < 0.05);
});

test('it winds up, then runs past its place', () => {
  assert.ok(poseAt(1.8).yaw < poseAt(1.4).yaw - 0.2);
  let most = 0;
  for (let t = 1.8; t < END; t += 0.01) most = Math.max(most, poseAt(t).yaw);
  assert.ok(most > poseAt(END).yaw + 0.05);
});

test('it has settled by the end', () => {
  const [last, end] = [poseAt(END - 1e-6), poseAt(END)];
  for (const key of ['open', 'yaw', 'pitch', 'rise'] as const) {
    assert.ok(Math.abs(last[key] - end[key]) < 2e-3, key);
  }
});
