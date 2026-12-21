// What the laptop does at each moment after it comes into view, in seconds. Springs, not curves:
// it winds up, lets go, runs a little past and settles.

export type Pose = {
  /** How far the lid is open: 0 is closed, and it may pass 1 for a moment. */
  open: number;
  /** The turn, in radians. Past half a turn it is the Acer; before it, the MacBook. */
  yaw: number;
  /** How far above the laptop the camera looks from, in radians. */
  pitch: number;
  /** How far below its place it still is, 1 to 0. */
  rise: number;
};

export const TURN = Math.PI * 2;
/** When it lets go of the turn, and when everything has settled. */
const RELEASE = 1.8;
export const END = 3.2;
/** At rest the laptop faces a little towards the text beside it. */
const REST = 0.34;
const WINDUP = 0.3;

const mix = (a: number, b: number, t: number) => a + (b - a) * t;

/** 0 before `from`, 1 after `to`, easing in and out between them. */
export function ease(x: number, from: number, to: number) {
  const t = Math.min(Math.max((x - from) / (to - from), 0), 1);
  return t * t * t * (t * (t * 6 - 15) + 10);
}

/** A spring let go at 0 towards 1: `speed` in radians a second, `grip` how little it overshoots. */
export function spring(t: number, speed: number, grip: number) {
  if (t <= 0) return 0;
  const swing = speed * Math.sqrt(1 - grip * grip);
  const wave = Math.cos(swing * t) + ((grip * speed) / swing) * Math.sin(swing * t);
  return 1 - Math.exp(-grip * speed * t) * wave;
}

export function poseAt(seconds: number): Pose {
  if (seconds >= END) return { open: 1, yaw: REST + TURN, pitch: 0.28, rise: 0 };
  const open = spring(seconds - 0.12, 6.5, 0.74);
  const back = WINDUP * ease(seconds, RELEASE - 0.34, RELEASE);
  return {
    open,
    yaw:
      mix(-0.5, REST, spring(seconds, 5, 0.85)) -
      back +
      (TURN + WINDUP) * spring(seconds - RELEASE, 9.5, 0.76),
    pitch: mix(0.55, 0.28, spring(seconds, 5, 0.9)),
    rise: 1 - spring(seconds, 6, 0.78),
  };
}
