// The app's springs (`tidal-glass/src/math.rs`).

export type SpringParams = { stiffness: number; damping: number };

export class Spring {
  velocity = 0;
  target: number;
  value: number;

  constructor(value: number) {
    this.value = value;
    this.target = value;
  }

  get settled() {
    return this.value === this.target && this.velocity === 0;
  }

  jump(value: number) {
    this.value = this.target = value;
    this.velocity = 0;
  }

  step(dt: number, { stiffness, damping }: SpringParams) {
    if (this.settled || dt <= 0) return;
    const span = Math.min(dt, 0.1);
    const steps = Math.min(Math.max(Math.ceil(span / 0.004), 1), 32);
    const h = span / steps;
    for (let i = 0; i < steps; i++) {
      this.velocity += ((this.target - this.value) * stiffness - this.velocity * damping) * h;
      this.value += this.velocity * h;
    }
    if (Math.abs(this.target - this.value) < 2e-3 && Math.abs(this.velocity) < 2e-2) {
      this.jump(this.target);
    }
  }
}
