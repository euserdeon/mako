//! The name of the Dock icon the pointer is on, in a bubble of glass over it: where it is. All of it
//! in pixels of the display.
//!
//! As on the Mac it is a label and no show: there at once, whole, on the icon's edge away from the
//! screen's, and going along with it as it is magnified. On another icon it is that one's, at once
//! too, and with nothing left to name it is gone in a moment.

use shell_core::{DockPosition, DockTheme};

use crate::dock_layout::{DOCK_SHELF_INSET, DockRenderScene, RectF};

/// Measured on the Mac's: 25 points high, 12 of them free at either side of the text of 13, and a
/// tip of 6.
pub const NAME_HEIGHT_DIP: f32 = 25.0;
pub const NAME_TEXT_DIP: f32 = 13.0;
const TEXT_PAD_DIP: f32 = 12.0;
const TIP_DIP: f32 = 6.0;
/// Between the tip and the icon.
const GAP_DIP: f32 = 8.0;
/// A name (a document's title) is cut past this.
pub const NAME_MAX_TEXT_DIP: f32 = 280.0;
/// Kept free to the edges of the display.
const MARGIN_DIP: f32 = 8.0;
/// Around the bubble, for its shadow.
pub const NAME_SHADOW_DIP: f32 = 28.0;

/// The tip is a drop half in the body, one liquid with it: how large, and how softly they join.
const DROP_DIP: f32 = 4.0;
const JOIN_DIP: f32 = 8.0;

/// How long, in seconds, it takes to be gone.
const FADE: f32 = 0.1;

/// The bubble as it is to be drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NamePose {
    pub body: RectF,
    pub radius: f32,
    /// The tip's drop: its middle and its radius.
    pub drop: [f32; 3],
    /// How softly the drop and the body are one.
    pub join: f32,
    /// `0..=1`.
    pub shown: f32,
}

impl NamePose {
    /// All it draws on, its shadow too.
    pub fn bounds(&self, scale: f32) -> RectF {
        let [x, y, r] = self.drop;
        let left = self.body.x.min(x - r);
        let top = self.body.y.min(y - r);
        let right = self.body.right().max(x + r);
        let bottom = self.body.bottom().max(y + r);
        let pad = NAME_SHADOW_DIP * scale;
        RectF::new(left - pad, top - pad, right - left + pad * 2.0, bottom - top + pad * 2.0)
    }
}

/// The part of `display` a Dock's names can come up on, for the window they are drawn in: one for
/// all of its icons, however far they are magnified.
pub fn name_stage(
    scene: &DockRenderScene,
    theme: &DockTheme,
    dock: RectF,
    display: RectF,
    scale: f32,
) -> RectF {
    let most = theme.max_magnification.max(1.0);
    let rest = scene.icon_reach(theme.base_icon_size, 0.0);
    let far = scene.icon_reach(theme.base_icon_size * most, (most - 1.0) * 5.0);
    // An icon's spring goes a little past where it is going.
    let slack = 6.0 * scale;
    let away = (GAP_DIP + TIP_DIP) * scale;
    let shadow = NAME_SHADOW_DIP * scale;
    let long = (NAME_MAX_TEXT_DIP + TEXT_PAD_DIP * 2.0) * scale;
    let (left, top, right, bottom) = match scene.position {
        DockPosition::Bottom => {
            let up = away + NAME_HEIGHT_DIP * scale + shadow + slack;
            let half = long * 0.5 + shadow;
            (dock.x - half, dock.y + far - up, dock.right() + half, dock.y + rest + slack)
        }
        DockPosition::Left => {
            let half = NAME_HEIGHT_DIP * scale + shadow;
            (dock.x + rest - slack, dock.y - half, dock.x + far + away + long + shadow, dock.bottom() + half)
        }
        DockPosition::Right => {
            let half = NAME_HEIGHT_DIP * scale + shadow;
            (dock.x + far - away - long - shadow, dock.y - half, dock.x + rest + slack, dock.bottom() + half)
        }
    };
    let (left, top) = (left.max(display.x).floor(), top.max(display.y).floor());
    let (right, bottom) = (right.min(display.right()).ceil(), bottom.min(display.bottom()).ceil());
    RectF::new(left, top, (right - left).max(1.0), (bottom - top).max(1.0))
}

/// The bubble over one Dock.
#[derive(Debug, Clone)]
pub struct NameBubble {
    position: DockPosition,
    scale: f32,
    display: RectF,
    /// Where the icon it names ends.
    at: (f32, f32),
    text_width: f32,
    /// `0..=1`, and whether it is on its way out.
    shown: f32,
    going: bool,
}

impl NameBubble {
    pub fn new(position: DockPosition, scale: f32, display: RectF) -> Self {
        Self { position, scale, display, at: (0.0, 0.0), text_width: 0.0, shown: 0.0, going: false }
    }

    /// Names the icon that ends at `at`, `text_width` pixels long.
    pub fn name(&mut self, at: (f32, f32), text_width: f32) {
        (self.at, self.text_width) = (at, text_width);
        (self.shown, self.going) = (1.0, false);
    }

    pub fn hide(&mut self) {
        self.going = self.is_visible();
    }

    /// Gone at once if it is going (Reduce motion).
    pub fn land(&mut self) {
        self.step(FADE);
    }

    pub fn step(&mut self, dt: f32) {
        if self.going {
            self.shown = (self.shown - dt / FADE).max(0.0);
            self.going = self.shown > 0.0;
        }
    }

    pub fn is_moving(&self) -> bool {
        self.going
    }

    /// Whether any of it is on the screen.
    pub fn is_visible(&self) -> bool {
        self.shown > 0.0
    }

    pub fn pose(&self) -> NamePose {
        let s = self.scale;
        let height = NAME_HEIGHT_DIP * s;
        let width = (self.text_width + TEXT_PAD_DIP * 2.0 * s).max(height);
        let radius = height * 0.5;
        let at = self.at;
        let (gap, tip) = (GAP_DIP * s, TIP_DIP * s);
        let drop = DROP_DIP * s;
        // Kept whole on the display: past its edge only the tip goes on to the icon.
        let margin = MARGIN_DIP * s;
        let keep = |middle: f32, half: f32, from: f32, to: f32| {
            let (least, most) = (from + margin + half, to - margin - half);
            if least > most { (from + to) * 0.5 } else { middle.clamp(least, most) }
        };
        let (body, drop) = match self.position {
            DockPosition::Bottom => {
                let middle = keep(at.0, width * 0.5, self.display.x, self.display.right());
                let bottom = at.1 - gap - tip;
                let room = width * 0.5 - radius;
                (
                    RectF::new(middle - width * 0.5, bottom - height, width, height),
                    [at.0.clamp(middle - room, middle + room), bottom + tip - drop, drop],
                )
            }
            DockPosition::Left | DockPosition::Right => {
                let middle = keep(at.1, radius, self.display.y, self.display.bottom());
                let y = middle - radius;
                if self.position == DockPosition::Left {
                    let near = at.0 + gap + tip;
                    (RectF::new(near, y, width, height), [near - tip + drop, middle, drop])
                } else {
                    let near = at.0 - gap - tip;
                    (RectF::new(near - width, y, width, height), [near + tip - drop, middle, drop])
                }
            }
        };
        NamePose { body, radius, drop, join: JOIN_DIP * s, shown: self.shown }
    }
}

impl DockRenderScene {
    /// How far into the canvas an icon `size` large standing on the shelf reaches, `lift` over it:
    /// its edge away from the screen's.
    pub fn icon_reach(&self, size: f32, lift: f32) -> f32 {
        match self.position {
            DockPosition::Bottom => self.pill_rect.bottom() - DOCK_SHELF_INSET - size - lift,
            DockPosition::Left => self.pill_rect.x + DOCK_SHELF_INSET + size + lift,
            DockPosition::Right => self.pill_rect.right() - DOCK_SHELF_INSET - size - lift,
        }
    }

    /// Where in the canvas the name of the icon in `slot` points at: the middle of its edge away
    /// from the screen's, pressed or not.
    pub fn name_point(&self, slot: &crate::IconSlotLayout) -> (f32, f32) {
        let (rect, inset) = (slot.rect, slot.press_inset);
        match self.position {
            DockPosition::Bottom => (rect.center_x(), rect.y - inset),
            DockPosition::Left => (rect.right() + inset, rect.center_y()),
            DockPosition::Right => (rect.x - inset, rect.center_y()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: RectF = RectF { x: -1366.0, y: 0.0, width: 1366.0, height: 768.0 };

    fn resting(position: DockPosition, scale: f32, at: (f32, f32), text: f32) -> NamePose {
        let mut bubble = NameBubble::new(position, scale, DISPLAY);
        bubble.name(at, text);
        bubble.pose()
    }

    #[test]
    fn it_is_as_large_as_the_macs_and_stands_over_its_icon() {
        for scale in [1.0, 1.5, 2.0] {
            let pose = resting(DockPosition::Bottom, scale, (-700.0, 600.0), 33.0 * scale);
            assert_eq!((pose.body.width, pose.body.height), (57.0 * scale, 25.0 * scale));
            assert_eq!(pose.body.center_x(), -700.0);
            assert_eq!(pose.radius, 12.5 * scale);
            let [x, y, r] = pose.drop;
            assert_eq!(x, -700.0);
            assert!((y + r - (600.0 - 8.0 * scale)).abs() < 1e-3, "the tip ends 8 over the icon");
            assert!((y + r - pose.body.bottom() - 6.0 * scale).abs() < 1e-3, "and is 6 long");
            assert_eq!(pose.shown, 1.0);
        }
    }

    #[test]
    fn beside_a_dock_at_the_side_it_points_at_it() {
        let left = resting(DockPosition::Left, 1.0, (-1300.0, 300.0), 40.0);
        assert_eq!(left.body.x, -1286.0);
        assert_eq!(left.body.center_y(), 300.0);
        assert_eq!(left.drop[0] - left.drop[2], -1292.0);
        let right = resting(DockPosition::Right, 1.0, (-70.0, 300.0), 40.0);
        assert_eq!(right.body.right(), -84.0);
        assert_eq!(right.drop[0] + right.drop[2], -78.0);
    }

    #[test]
    fn at_the_edge_of_the_display_it_stays_whole_and_its_tip_on_the_icon() {
        let pose = resting(DockPosition::Bottom, 1.0, (-1330.0, 600.0), 200.0);
        assert_eq!(pose.body.x, -1358.0);
        assert_eq!(pose.drop[0], -1330.0);
        // Too near the corner for a tip, it is where the body's side is straight.
        let pose = resting(DockPosition::Bottom, 1.0, (-1360.0, 600.0), 200.0);
        assert_eq!(pose.drop[0], pose.body.x + pose.radius);
        // Longer than the display is wide it is in the middle of it, not in a panic.
        let pose = resting(DockPosition::Bottom, 1.0, (-1330.0, 600.0), 2000.0);
        assert_eq!(pose.body.center_x(), -683.0);
    }

    /// Nothing of it grows, slides or bounces: a label under a pointer that goes along the row would
    /// never be still to be read.
    #[test]
    fn it_is_whole_at_once_on_every_icon() {
        let mut bubble = NameBubble::new(DockPosition::Bottom, 1.0, DISPLAY);
        assert!(!bubble.is_visible() && !bubble.is_moving());
        for (at, text) in [((-700.0, 600.0), 33.0), ((-690.0, 590.0), 33.0), ((-630.0, 590.0), 90.0)] {
            bubble.name(at, text);
            let pose = bubble.pose();
            assert_eq!((pose.body.center_x(), pose.body.width), (at.0, text + 24.0));
            assert_eq!(pose.shown, 1.0);
            assert!(!bubble.is_moving());
            bubble.step(1.0 / 120.0);
            assert_eq!(bubble.pose(), pose);
        }
    }

    #[test]
    fn it_fades_where_it_is_and_is_whole_again_if_asked_meanwhile() {
        let mut bubble = NameBubble::new(DockPosition::Bottom, 1.0, DISPLAY);
        bubble.name((-700.0, 600.0), 60.0);
        let whole = bubble.pose();
        bubble.hide();
        for _ in 0..3 {
            bubble.step(1.0 / 120.0);
        }
        let going = bubble.pose();
        assert!(going.shown > 0.5 && going.shown < 1.0 && bubble.is_moving());
        assert_eq!(NamePose { shown: 1.0, ..going }, whole);
        bubble.name((-640.0, 600.0), 60.0);
        assert_eq!((bubble.pose().shown, bubble.pose().body.center_x()), (1.0, -640.0));
        assert!(!bubble.is_moving());
        bubble.hide();
        let took = (1..60).find(|_| {
            bubble.step(1.0 / 120.0);
            !bubble.is_moving()
        });
        assert!(took.is_some_and(|frames| frames <= 13), "{took:?} frames at 120 Hz");
        assert!(!bubble.is_visible());
        // Nothing there, there is nothing to go.
        bubble.hide();
        assert!(!bubble.is_moving());
    }

    /// A Dock on each side, the pointer along the whole row of it, magnified: there is a name all the
    /// way but for the lines between its parts, it is the icon's a click there opens, and all of its
    /// bubble is on the part of the display that was set aside for it.
    #[test]
    fn along_the_row_there_is_always_a_name_and_room_for_it() {
        use crate::{DockUiState, HitResult};
        use shell_core::{DockConfig, DockModel};
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        for (position, scale) in [
            (DockPosition::Bottom, 1.0),
            (DockPosition::Bottom, 2.0),
            (DockPosition::Left, 1.0),
            (DockPosition::Right, 1.5),
        ] {
            let theme = DockTheme::light();
            let mut ui = DockUiState::new();
            ui.set_position(position);
            let (w, h) = DockUiState::required_canvas_size_for_position(
                model.items().len(),
                model.utilities().len(),
                2,
                &theme,
                1920,
                position,
            );
            let run = |ui: &mut DockUiState, hover: Option<(f32, f32)>| {
                ui.set_hover(hover);
                for _ in 0..240 {
                    ui.step(
                        1.0 / 120.0,
                        model.items(),
                        model.pinned_count(),
                        model.has_separator(),
                        &theme,
                        (w, h),
                    );
                }
                ui.build_scene(
                    model.items(),
                    model.pinned_count(),
                    model.has_separator(),
                    &theme,
                    (w, h),
                )
            };
            let rest = run(&mut ui, None);
            assert!(rest.icons.len() > 2);
            let display = RectF::new(-4000.0, -4000.0, 9000.0, 9000.0);
            let dock = RectF::new(-1000.0, 300.0, w as f32, h as f32);
            let stage = name_stage(&rest, &theme, dock, display, scale);
            let (first, last) = (rest.icons[0].rect, rest.icons[rest.icons.len() - 1].rect);
            let mut names = 0;
            for step in 0..=40 {
                let t = step as f32 / 40.0;
                let to = |a: f32, b: f32| a + (b - a) * t;
                let at = if position.is_vertical() {
                    (first.center_x(), to(first.y, last.bottom()))
                } else {
                    (to(first.x, last.right()), first.center_y())
                };
                let scene = run(&mut ui, Some(at));
                // Its window is made for the stage, and must not be made anew as icons grow.
                assert_eq!(name_stage(&scene, &theme, dock, display, scale), stage);
                let Some(slot) = DockUiState::named_at(&scene, at.0, at.1, theme.icon_gap) else {
                    let between = scene.separators.iter().any(|line| {
                        let (middle, at) = if position.is_vertical() {
                            (line.center_y(), at.1)
                        } else {
                            (line.center_x(), at.0)
                        };
                        (middle - at).abs() < theme.separator_width
                    });
                    assert!(between, "{position:?}: no name at {at:?}");
                    continue;
                };
                names += 1;
                match DockUiState::hit_test(&scene, at.0, at.1) {
                    HitResult::Item(index) => assert_eq!(slot.item_index, index),
                    HitResult::Utility(index) => assert_eq!(slot.utility_index, Some(index)),
                    other => assert_eq!(other, HitResult::PillBackground),
                }
                let point = scene.name_point(slot);
                let mut bubble = NameBubble::new(position, scale, display);
                bubble.name((dock.x + point.0, dock.y + point.1), NAME_MAX_TEXT_DIP * scale);
                let drawn = bubble.pose().bounds(scale);
                // Its shadow may go under the Dock's glass, out of the stage; the bubble may not.
                let pad = NAME_SHADOW_DIP * scale;
                let body = RectF::new(
                    drawn.x + pad,
                    drawn.y + pad,
                    drawn.width - pad * 2.0,
                    drawn.height - pad * 2.0,
                );
                assert!(
                    body.x >= stage.x
                        && body.y >= stage.y
                        && body.right() <= stage.right()
                        && body.bottom() <= stage.bottom(),
                    "{position:?} at {scale}: {body:?} in {stage:?}"
                );
            }
            assert!(names > 30, "{names}");
        }
    }

    #[test]
    fn a_dragged_or_leaving_icon_has_no_name() {
        let slot = |x: f32, dragged: bool, leaving: Option<&str>| crate::IconSlotLayout {
            item_index: 0,
            utility_index: None,
            rect: RectF::new(x, 60.0, 48.0, 48.0),
            scale: 1.0,
            is_running: false,
            is_focused: false,
            needs_attention: false,
            dot_center: (0.0, 0.0),
            leaving: leaving.map(str::to_owned),
            press_inset: 0.0,
            opacity: 1.0,
            is_dragged: dragged,
            drop_highlight: 0.0,
        };
        let mut scene = DockRenderScene {
            canvas_width: 300,
            canvas_height: 120,
            pill_rect: RectF::new(40.0, 50.0, 200.0, 65.0),
            icons: vec![slot(60.0, false, None)],
            ..DockRenderScene::default()
        };
        let named = |scene: &DockRenderScene| {
            crate::DockUiState::named_at(scene, 80.0, 80.0, 6.5).is_some()
        };
        assert!(named(&scene));
        scene.icons = vec![slot(60.0, true, None)];
        assert!(!named(&scene));
        scene.icons = vec![slot(60.0, false, Some("gone"))];
        assert!(!named(&scene));
    }

    #[test]
    fn with_less_motion_it_is_just_gone() {
        let mut bubble = NameBubble::new(DockPosition::Bottom, 1.0, DISPLAY);
        bubble.name((-700.0, 600.0), 60.0);
        bubble.land();
        assert_eq!(bubble.pose().shown, 1.0);
        bubble.hide();
        bubble.land();
        assert!(!bubble.is_visible() && !bubble.is_moving());
    }
}
