//! The chrome's motion: the sidebar, the tab strip and the Favorites bar slide open and closed,
//! and tabs glide to their new places. Springs that settle and stop, so a still window draws
//! nothing.

use std::collections::HashMap;

use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};

/// The slide of a whole part, as a fraction of it: quick, with a soft stop.
const SLIDE: SpringSpec = SpringSpec {
    stiffness: 420.0,
    zeta: 0.95,
    pos_eps: 0.002,
    vel_eps: 0.02,
};
/// A tab gliding, in pixels.
const GLIDE: SpringSpec = SpringSpec {
    stiffness: 480.0,
    zeta: 0.95,
    pos_eps: 0.4,
    vel_eps: 4.0,
};

/// How far open each sliding part is (0 closed, 1 open).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Slide {
    pub sidebar: f32,
    pub strip: f32,
    pub favorites: f32,
}

pub(super) struct Transitions {
    sidebar: DampedSpring,
    strip: DampedSpring,
    favorites: DampedSpring,
    /// By tab: where its left edge and width are.
    tabs: HashMap<u64, (DampedSpring, DampedSpring)>,
}

impl Default for Transitions {
    fn default() -> Self {
        Self {
            sidebar: DampedSpring::new(0.0, SLIDE),
            strip: DampedSpring::new(0.0, SLIDE),
            favorites: DampedSpring::new(0.0, SLIDE),
            tabs: HashMap::new(),
        }
    }
}

impl Transitions {
    /// Where the parts are now.
    pub(super) fn slide(&self) -> Slide {
        Slide {
            sidebar: self.sidebar.value.clamp(0.0, 1.0),
            strip: self.strip.value.clamp(0.0, 1.0),
            favorites: self.favorites.value.clamp(0.0, 1.0),
        }
    }

    /// Heads for `to`, or goes there at once when `animate` is false.
    pub(super) fn aim(&mut self, to: Slide, animate: bool) {
        for (spring, target) in [
            (&mut self.sidebar, to.sidebar),
            (&mut self.strip, to.strip),
            (&mut self.favorites, to.favorites),
        ] {
            if animate {
                spring.set_target(target);
            } else {
                spring.snap(target);
            }
        }
    }

    /// Where tab `id` is now, on its way to `(x, width)`. A tab seen for the first time grows
    /// from nothing at its place.
    pub(super) fn tab(&mut self, id: u64, x: f32, width: f32, animate: bool) -> (f32, f32) {
        let (left, wide) = self.tabs.entry(id).or_insert_with(|| {
            let start = if animate { 0.0 } else { width };
            (DampedSpring::new(x, GLIDE), DampedSpring::new(start, GLIDE))
        });
        if animate {
            left.set_target(x);
            wide.set_target(width);
        } else {
            left.snap(x);
            wide.snap(width);
        }
        (left.value, wide.value.max(0.0))
    }

    /// Where tab `id` is now, its target unchanged.
    #[cfg(test)]
    pub(super) fn tab_now(&self, id: u64) -> Option<(f32, f32)> {
        self.tabs.get(&id).map(|(x, w)| (x.value, w.value.max(0.0)))
    }

    /// Forgets tabs that are gone.
    pub(super) fn keep_tabs(&mut self, ids: &[u64]) {
        self.tabs.retain(|id, _| ids.contains(id));
    }

    pub(super) fn moving(&self) -> bool {
        self.sidebar.is_moving()
            || self.strip.is_moving()
            || self.favorites.is_moving()
            || self.tabs.values().any(|(x, w)| x.is_moving() || w.is_moving())
    }

    /// Steps everything `dt` seconds. True when anything moved.
    pub(super) fn step(&mut self, dt: f32, motion: MotionPreference) -> bool {
        let mut moved = self.sidebar.step_with_motion(dt, motion);
        moved |= self.strip.step_with_motion(dt, motion);
        moved |= self.favorites.step_with_motion(dt, motion);
        for (x, w) in self.tabs.values_mut() {
            moved |= x.step_with_motion(dt, motion);
            moved |= w.step_with_motion(dt, motion);
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: Slide = Slide {
        sidebar: 1.0,
        strip: 1.0,
        favorites: 0.0,
    };

    #[test]
    fn a_part_slides_in_and_then_stops_asking_for_frames() {
        let mut t = Transitions::default();
        t.aim(OPEN, true);
        assert!(t.moving());
        let mut frames = 0;
        while t.moving() && frames < 240 {
            t.step(1.0 / 120.0, MotionPreference::Full);
            frames += 1;
        }
        assert!(!t.moving(), "settled");
        assert!((24..120).contains(&frames), "quick: {frames} frames");
        assert_eq!(t.slide(), OPEN);
    }

    #[test]
    fn reduced_motion_goes_straight_there() {
        let mut t = Transitions::default();
        t.aim(OPEN, true);
        t.step(1.0 / 120.0, MotionPreference::Reduced);
        assert!(!t.moving());
        assert_eq!(t.slide(), OPEN);
    }

    #[test]
    fn a_new_tab_grows_and_a_tab_glides() {
        let mut t = Transitions::default();
        assert_eq!(t.tab(1, 10.0, 200.0, false), (10.0, 200.0));
        assert_eq!(t.tab(2, 210.0, 200.0, true), (210.0, 0.0), "grows from nothing");
        let (x, _) = t.tab(1, 50.0, 200.0, true);
        assert_eq!(x, 10.0, "not there yet");
        while t.moving() {
            t.step(1.0 / 120.0, MotionPreference::Full);
        }
        assert_eq!(t.tab_now(1), Some((50.0, 200.0)));
        assert_eq!(t.tab_now(2), Some((210.0, 200.0)));
        t.keep_tabs(&[2]);
        assert_eq!(t.tab_now(1), None);
    }
}
