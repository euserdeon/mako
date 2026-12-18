//! A highlight that glides from one rectangle to the next on a spring (e.g., the selected day
//! of a calendar month). It stretches along its travel while keeping its area, then settles
//! cleanly to 0% idle.

use std::time::Instant;

use crate::geom::RectF;
use crate::motion::spring_step;

/// Spring physics behind one gliding rectangular highlight. `K` identifies the marked target.
pub struct RectGlide<K> {
    key: Option<K>,
    /// `[x, y, width, height]`.
    now: [f32; 4],
    velocity: [f32; 4],
    target: [f32; 4],
    moving: bool,
    last_step: Option<Instant>,
    reduced_motion: bool,
}

impl<K> Default for RectGlide<K> {
    fn default() -> Self {
        Self {
            key: None,
            now: [0.0; 4],
            velocity: [0.0; 4],
            target: [0.0; 4],
            moving: false,
            last_step: None,
            reduced_motion: false,
        }
    }
}

fn parts(rect: RectF) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

impl<K: Copy + PartialEq> RectGlide<K> {
    const STIFFNESS: f32 = 520.0;
    const ZETA: f32 = 0.84;

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.now = self.target;
            self.velocity = [0.0; 4];
            self.moving = false;
            self.last_step = None;
        }
    }

    /// Marks `key`, laid out at `rect`; `None` clears the mark. A new key glides there (or snaps
    /// immediately under reduced motion); resizing the same key follows without gliding.
    pub fn aim(&mut self, mark: Option<(K, RectF)>) {
        let Some((key, rect)) = mark else {
            let reduced_motion = self.reduced_motion;
            *self = Self {
                reduced_motion,
                ..Self::default()
            };
            return;
        };
        let target = parts(rect);
        if self.reduced_motion {
            self.key = Some(key);
            self.target = target;
            self.now = target;
            self.velocity = [0.0; 4];
            self.moving = false;
            self.last_step = None;
            return;
        }
        match self.key {
            Some(current) if current == key => {
                if target != self.target {
                    self.target = target;
                    if !self.moving {
                        self.now = target;
                    }
                }
            }
            Some(_) => {
                self.key = Some(key);
                self.target = target;
                self.moving = true;
            }
            None => {
                self.key = Some(key);
                self.target = target;
                self.now = target;
            }
        }
    }

    pub fn is_moving(&self) -> bool {
        !self.reduced_motion && self.moving
    }

    /// Where the highlight is drawn: stretched along travel while moving, preserving area.
    pub fn drawn(&self) -> Option<RectF> {
        self.key?;
        let [x, y, w, h] = self.now;
        let (w, h) = (w.max(1.0), h.max(1.0));
        if self.reduced_motion {
            return Some(RectF::new(x, y, w, h));
        }
        let along_x = (self.velocity[0].abs() / (w * 14.0)).min(0.22);
        let along_y = (self.velocity[1].abs() / (h * 14.0)).min(0.22);
        let width = w * (1.0 + along_x) / (1.0 + along_y * 0.6);
        let height = h * (1.0 + along_y) / (1.0 + along_x * 0.6);
        Some(RectF::new(
            x + (w - width) * 0.5,
            y + (h - height) * 0.5,
            width,
            height,
        ))
    }

    /// Advances springs to `now`; returns `true` while moving and settles cleanly to 0% idle.
    pub fn step(&mut self, now: Instant) -> bool {
        if self.reduced_motion || !self.moving {
            self.moving = false;
            self.last_step = None;
            return false;
        }
        let dt = self.last_step.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.last_step = Some(now);
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            for i in 0..4 {
                spring_step(
                    &mut self.now[i],
                    &mut self.velocity[i],
                    self.target[i],
                    Self::STIFFNESS,
                    Self::ZETA,
                    h,
                );
            }
            left -= h;
        }
        let settled = (0..4)
            .all(|i| (self.now[i] - self.target[i]).abs() < 0.05 && self.velocity[i].abs() < 2.0);
        if settled {
            self.now = self.target;
            self.velocity = [0.0; 4];
            self.moving = false;
            self.last_step = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn highlight_glides_stretched_and_settles_to_zero_idle() {
        let mut glide = RectGlide::<u8>::default();
        assert!(glide.drawn().is_none());
        let first = RectF::new(10.0, 10.0, 40.0, 30.0);
        glide.aim(Some((1, first)));
        assert!(!glide.is_moving());
        assert_eq!(glide.drawn(), Some(first));
        let second = RectF::new(170.0, 10.0, 40.0, 30.0);
        glide.aim(Some((2, second)));
        let mut now = Instant::now();
        let (mut widest, mut frames) = (0.0f32, 0);
        while glide.is_moving() {
            now += Duration::from_millis(8);
            glide.step(now);
            let drawn = glide.drawn().unwrap();
            widest = widest.max(drawn.width);
            frames += 1;
            assert!(frames < 200);
        }
        assert!(widest > 44.0);
        assert_eq!(glide.drawn(), Some(second));
        assert!(!glide.step(now + Duration::from_millis(8)));
        glide.aim(None);
        assert!(glide.drawn().is_none());
    }

    #[test]
    fn rect_glide_reduced_motion_snaps_immediately() {
        let mut glide = RectGlide::<u8>::default();
        glide.set_reduced_motion(true);
        let first = RectF::new(10.0, 10.0, 40.0, 30.0);
        let second = RectF::new(170.0, 10.0, 40.0, 30.0);
        glide.aim(Some((1, first)));
        glide.aim(Some((2, second)));
        assert!(!glide.is_moving());
        assert_eq!(glide.drawn(), Some(second));
        assert!(!glide.step(Instant::now()));
    }
}
