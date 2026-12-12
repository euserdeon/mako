//! A highlight that glides from one place to the next on a spring: the selected day of a
//! month, say. It stretches along its travel with its speed, keeping its area, like a drop of
//! something thick, and lands exactly where it is going.

use std::time::Instant;

use mako_ui::motion::spring_step as spring;
use shell_ui::RectF;

/// The spring behind one gliding highlight. `K` names what it marks (a day).
pub(crate) struct RectGlide<K> {
    key: Option<K>,
    /// x, y, width, height.
    now: [f32; 4],
    velocity: [f32; 4],
    target: [f32; 4],
    moving: bool,
    last_step: Option<Instant>,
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
        }
    }
}

fn parts(rect: RectF) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

impl<K: Copy + PartialEq> RectGlide<K> {
    const STIFFNESS: f32 = 520.0;
    /// Viscous: the faintest overshoot.
    const ZETA: f32 = 0.84;

    /// Marks `key`, laid out at `rect`; `None` when nothing is marked (it then appears where
    /// the next one is, without gliding). Another key glides there; the same one moved (the
    /// window was resized) is followed at once.
    pub(crate) fn aim(&mut self, mark: Option<(K, RectF)>) {
        let Some((key, rect)) = mark else {
            *self = Self::default();
            return;
        };
        let target = parts(rect);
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

    pub(crate) fn is_moving(&self) -> bool {
        self.moving
    }

    /// Where the highlight is drawn: stretched along its travel while it is fast, its area
    /// kept. `None` while nothing is marked.
    pub(crate) fn drawn(&self) -> Option<RectF> {
        self.key?;
        let [x, y, w, h] = self.now;
        let (w, h) = (w.max(1.0), h.max(1.0));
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

    /// Advances to `now`; `true` while it moved. It lands exactly on its mark.
    pub(crate) fn step(&mut self, now: Instant) -> bool {
        if !self.moving {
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
                spring(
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
    fn the_highlight_glides_stretched_to_its_new_mark_and_lands_exactly() {
        let mut glide = RectGlide::<u8>::default();
        assert!(glide.drawn().is_none());
        let first = RectF::new(10.0, 10.0, 40.0, 30.0);
        glide.aim(Some((1, first)));
        assert!(!glide.is_moving(), "the first mark is taken at once");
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
            assert!(
                (drawn.width * drawn.height - 1200.0).abs() < 1200.0 * 0.2,
                "about the same area"
            );
            frames += 1;
            assert!(frames < 200, "it never landed");
        }
        assert!(widest > 44.0, "it stretches along its travel: {widest}");
        assert_eq!(glide.drawn(), Some(second));
        assert!(!glide.step(now + Duration::from_millis(8)));
        // The same mark moved (a resize) is followed without a glide; no mark clears it.
        let moved = RectF::new(180.0, 20.0, 44.0, 32.0);
        glide.aim(Some((2, moved)));
        assert!(!glide.is_moving());
        assert_eq!(glide.drawn(), Some(moved));
        glide.aim(None);
        assert!(glide.drawn().is_none());
    }
}
