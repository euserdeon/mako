//! How icons and names glide to where they lie next: to other cells, and to another size.

use std::collections::{BTreeSet, HashMap};

use mako_ui::RectF;
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};

use crate::grid::NodeKey;

/// The longest step, after a frame that took its time.
const LONGEST_STEP: f32 = 0.05;

fn glide(at: f32) -> DampedSpring {
    DampedSpring::new(at, SpringSpec::DESKTOP_GLIDE)
}

/// What moves of a node: its icon's middle and size, and its name's middle and top, in points.
pub(crate) type Pose = [f32; 5];

pub(crate) fn pose(icon: RectF, label: RectF) -> Pose {
    [icon.center_x(), icon.center_y(), icon.width, label.center_x(), label.y]
}

#[derive(Debug, Default)]
pub(crate) struct Motion {
    /// Where each node lies, and on which display.
    laid: HashMap<NodeKey, (usize, Pose)>,
    moving: HashMap<NodeKey, [DampedSpring; 5]>,
    reduced_motion: bool,
}

impl Motion {
    pub(crate) const fn is_reduced(&self) -> bool {
        self.reduced_motion
    }

    pub(crate) fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.moving.clear();
        }
    }

    /// The nodes lie here from now on. Those that were on the same display glide there.
    pub(crate) fn lie(&mut self, nodes: Vec<(NodeKey, usize, Pose)>) {
        let was_laid = std::mem::take(&mut self.laid);
        let mut was_moving = std::mem::take(&mut self.moving);
        for (key, display, pose) in nodes {
            if !self.reduced_motion
                && let Some((before, from)) = was_laid.get(&key)
                && *before == display
            {
                let mut glides = was_moving.remove(&key).unwrap_or_else(|| from.map(glide));
                for (spring, to) in glides.iter_mut().zip(pose) {
                    spring.set_target(to);
                }
                if glides.iter().any(DampedSpring::is_moving) {
                    self.moving.insert(key.clone(), glides);
                }
            }
            self.laid.insert(key, (display, pose));
        }
    }

    /// A node was let go somewhere: it sets out from there.
    pub(crate) fn put(&mut self, key: &NodeKey, display: usize, pose: Pose) {
        self.moving.remove(key);
        self.laid.insert(key.clone(), (display, pose));
    }

    /// `dt` seconds went by. Returns the displays something moved on.
    pub(crate) fn step(&mut self, dt: f32) -> BTreeSet<usize> {
        let dt = dt.clamp(0.0, LONGEST_STEP);
        let motion = MotionPreference::from_reduced(self.reduced_motion);
        let displays = self.displays();
        self.moving.retain(|_, glides| {
            glides.iter_mut().for_each(|spring| {
                spring.step_with_motion(dt, motion);
            });
            glides.iter().any(DampedSpring::is_moving)
        });
        displays
    }

    /// The displays something moves on.
    pub(crate) fn displays(&self) -> BTreeSet<usize> {
        let of = |key| self.laid.get(key).map(|(display, _)| *display);
        self.moving.keys().filter_map(of).collect()
    }

    /// Where a node is right now, while it moves.
    pub(crate) fn shown(&self, key: &NodeKey) -> Option<Pose> {
        self.moving.get(key).map(|glides| glides.map(|spring| spring.value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 120.0;

    #[test]
    fn a_glide_gets_there_without_passing_it_at_any_frame_rate() {
        let ways = [30.0, 60.0, 120.0].map(|hz: f32| {
            let mut spring = glide(0.0);
            spring.set_target(100.0);
            let mut quarter = 0.0;
            for frame in 1..=(hz as usize) {
                let before = spring.value;
                spring.step(1.0 / hz);
                assert!(spring.value >= before && spring.value <= 100.001);
                if frame == hz as usize / 5 {
                    quarter = spring.value;
                }
            }
            assert!(spring.is_settled());
            quarter
        });
        assert!((ways[0] - ways[2]).abs() < 0.5, "{ways:?}");
    }

    #[test]
    fn a_slider_dragged_step_by_step_moves_things_evenly() {
        let mut spring = glide(0.0);
        let mut steps = Vec::new();
        for frame in 0..120 {
            // Eight points further every twelfth frame.
            if frame % 12 == 0 {
                spring.set_target(spring.target + 8.0);
            }
            let before = spring.value;
            spring.step(FRAME);
            steps.push(spring.value - before);
        }
        // Once on its way, it never stops between two steps of the slider.
        let on_its_way = &steps[40..];
        let (least, most) = on_its_way
            .iter()
            .fold((f32::MAX, 0.0f32), |(least, most), step| (least.min(*step), most.max(*step)));
        assert!(least > 0.5 * most, "{least} to {most}");
        // And its speed has no corners.
        for pair in on_its_way.windows(2) {
            assert!((pair[1] - pair[0]).abs() < 0.2 * most);
        }
    }
}
