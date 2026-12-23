//! When the Dock is on screen: always, only while the pointer brings it back from its edge
//! ("Automatically hide and show the Dock"), or only while no window covers it. A full-screen
//! app hides it in every mode, on its own display only (`full_screen_on`): each display decides
//! for itself, as on macOS.
//!
//! Pure logic: the host feeds what it knows (pointer, windows, menus) with the time, and gets
//! back whether the Dock shows and when to ask again. Nothing here polls or keeps a timer.

use crate::i18n::SettingsStrings;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::ScreenRect;

/// `Settings → Desktop & Dock → Automatically hide and show the Dock`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockHideMode {
    /// The Dock stays, and keeps its strip of the screen: maximized windows stop above it.
    #[default]
    Never,
    /// The Dock hides, and comes back while the pointer is at its edge of the screen.
    Always,
    /// The Dock stays until a window covers it, then hides as in `Always`.
    WhenCovered,
}

impl DockHideMode {
    pub const ALL: [Self; 3] = [Self::Never, Self::Always, Self::WhenCovered];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Never => t.never,
            Self::Always => t.always,
            Self::WhenCovered => t.when_covered,
        }
    }

    /// Whether the Dock keeps its strip of the screen for itself.
    pub const fn reserves(self) -> bool {
        matches!(self, Self::Never)
    }
}

/// How long the Dock stays after the pointer leaves it, so a short slip off it does not hide it.
pub const HIDE_DELAY: Duration = Duration::from_millis(260);
/// How close to the edge (in points) the pointer still counts as near it: a hand that slips a
/// few pixels off the very edge while waiting keeps the Dock coming, and the pointer crossing
/// the gap between the edge and the Dock keeps it.
pub const NEAR_EDGE_DIPS: f32 = 14.0;

/// What the host knows right now.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityInput {
    pub mode: DockHideMode,
    /// The app in front fills the Dock's display.
    pub full_screen: bool,
    /// A window lies over the Dock's place on screen.
    pub covered: bool,
    /// The pointer is on the Dock.
    pub over_dock: bool,
    /// The pointer rests on the edge strip that brings the Dock back.
    pub at_edge: bool,
    /// How long the pointer rests at the edge before the Dock comes back
    /// (`Settings → Desktop & Dock → Delay before showing`): zero brings it back the moment the
    /// pointer touches the edge.
    pub reveal_delay: Duration,
    /// The pointer is within `NEAR_EDGE_DIPS` of the edge, on or off the strip.
    pub near_edge: bool,
    /// A window is on its way into the Dock or out of it: it is there to take it or give it.
    pub receiving: bool,
    /// A menu of the Dock is open or a button is held on it: it never hides under the user.
    pub engaged: bool,
}

/// What the host should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityState {
    pub shown: bool,
    /// The edge strip that brings the Dock back is wanted.
    pub edge_trigger: bool,
    /// Ask again at this time, even if nothing else changes (a delay running out).
    pub wake_at: Option<Duration>,
}

/// Whether the Dock shows, with the delays that are running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockVisibility {
    shown: bool,
    reveal_at: Option<Duration>,
    hide_at: Option<Duration>,
}

impl Default for DockVisibility {
    fn default() -> Self {
        Self::new()
    }
}

impl DockVisibility {
    /// Shown, as the Dock starts.
    pub const fn new() -> Self {
        Self {
            shown: true,
            reveal_at: None,
            hide_at: None,
        }
    }

    pub const fn shown(&self) -> bool {
        self.shown
    }

    /// Takes in `input` at time `now` (any clock that only goes forward).
    pub fn update(&mut self, input: VisibilityInput, now: Duration) -> VisibilityState {
        if input.full_screen && !input.engaged {
            // A game or a video owns the display: no Dock, and nothing on top that the pointer
            // could catch (an edge window would also cost the game its direct presentation).
            *self = Self {
                shown: false,
                reveal_at: None,
                hide_at: None,
            };
            return self.state(false);
        }
        let hides_at_rest = match input.mode {
            DockHideMode::Never => false,
            DockHideMode::Always => true,
            DockHideMode::WhenCovered => input.covered,
        };
        if !hides_at_rest {
            *self = Self::new();
            return self.state(false);
        }

        let holding =
            input.over_dock || input.engaged || input.receiving || input.at_edge || input.near_edge;
        if self.shown {
            self.reveal_at = None;
            if holding {
                self.hide_at = None;
            } else if now >= *self.hide_at.get_or_insert(now + HIDE_DELAY) {
                self.shown = false;
                self.hide_at = None;
            }
        } else {
            self.hide_at = None;
            if input.over_dock || input.engaged || input.receiving {
                // Back on the Dock while it slides away, or a window is coming to it.
                self.shown = true;
                self.reveal_at = None;
            } else if input.at_edge || (input.near_edge && self.reveal_at.is_some()) {
                // At the edge; slipping a few pixels off it keeps a wait running.
                if now >= *self.reveal_at.get_or_insert(now + input.reveal_delay) {
                    self.shown = true;
                    self.reveal_at = None;
                }
            } else {
                self.reveal_at = None;
            }
        }
        self.state(true)
    }

    fn state(&self, edge_trigger: bool) -> VisibilityState {
        VisibilityState {
            shown: self.shown,
            edge_trigger,
            wake_at: self.hide_at.or(self.reveal_at),
        }
    }
}

/// How far the Dock has slid off its edge: `0` in place, `1` gone. A critically damped spring,
/// so it starts at once and never overshoots past the edge. Coming back is quicker than going:
/// in place in about a quarter of a second, where going away takes about two fifths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockSlide {
    value: f32,
    velocity: f32,
    target: f32,
}

impl Default for DockSlide {
    fn default() -> Self {
        Self::shown()
    }
}

impl DockSlide {
    /// Sliding away.
    const STIFFNESS: f32 = 20.0;
    /// Coming back: the pointer is waiting for it.
    const SHOW_STIFFNESS: f32 = 34.0;
    const SETTLE: f32 = 0.002;

    pub const fn shown() -> Self {
        Self {
            value: 0.0,
            velocity: 0.0,
            target: 0.0,
        }
    }

    /// Already gone, with nothing to animate (a full-screen app took the display).
    pub const fn hidden() -> Self {
        Self {
            value: 1.0,
            velocity: 0.0,
            target: 1.0,
        }
    }

    pub const fn value(&self) -> f32 {
        self.value
    }

    /// Slides towards hidden (`true`) or shown.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.target = if hidden { 1.0 } else { 0.0 };
    }

    pub fn is_hidden(&self) -> bool {
        self.target >= 1.0
    }

    /// At rest at its target.
    pub fn settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    /// Advances by `dt` seconds. Returns whether it still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.settled() {
            return false;
        }
        // Exact critically damped step, stable for any `dt`.
        let w = if self.is_hidden() {
            Self::STIFFNESS
        } else {
            Self::SHOW_STIFFNESS
        };
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let decay = (-w * dt).exp();
        let x = (x0 + (v0 + w * x0) * dt) * decay;
        let v = (v0 - (v0 + w * x0) * w * dt) * decay;
        if x.abs() < Self::SETTLE && v.abs() < Self::SETTLE * w {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        self.value = (self.target + x).clamp(0.0, 1.0);
        self.velocity = v;
        true
    }
}

/// Whether the app in front fills `monitor`: a full-screen app, game or video. A maximized
/// window is not one, even where nothing is reserved and it reaches every edge.
pub fn is_full_screen(window: ScreenRect, maximized: bool, monitor: ScreenRect) -> bool {
    !maximized
        && !monitor.is_empty()
        && window.x <= monitor.x
        && window.y <= monitor.y
        && window.right() >= monitor.right()
        && window.bottom() >= monitor.bottom()
}

/// What is known of a window that may fill a display: the app in front, or the one that filled
/// it last time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullScreenCandidate {
    /// The window, as the platform names it (an `HWND`).
    pub id: isize,
    /// Where it is on screen.
    pub rect: ScreenRect,
    /// Maximized with a frame: a window, not a full-screen app (`is_full_screen`).
    pub maximized: bool,
    /// Alive, shown and not minimized.
    pub shown: bool,
}

impl FullScreenCandidate {
    /// Whether it fills `display`.
    pub fn fills(self, display: ScreenRect) -> bool {
        self.shown && is_full_screen(self.rect, self.maximized, display)
    }
}

/// The window that fills `display` full screen, if any, for the Dock, the menu bar and the
/// island of that display. Each display decides for itself: an app full screen on one hides
/// nothing on another, and one that covers several displays hides them all.
///
/// `front` is the app in front (`None` when it is the desktop or Mako itself). `previous` is the
/// window that filled `display` when it was last asked: a video left playing full screen there
/// keeps it while the user works on another display, until another app comes forward on this one.
pub fn full_screen_on(
    display: ScreenRect,
    front: Option<FullScreenCandidate>,
    previous: Option<FullScreenCandidate>,
) -> Option<isize> {
    if let Some(front) = front {
        if front.fills(display) {
            return Some(front.id);
        }
        let rect = front.rect;
        if display.contains(rect.x + rect.width / 2, rect.y + rect.height / 2) {
            // Another app came forward on this display.
            return None;
        }
    }
    previous
        .filter(|window| window.fills(display))
        .map(|window| window.id)
}

/// Whether a window whose visible frame is `frame` lies over the Dock's place `dock`. Touching
/// is not covering: a window maximized above a reserved Dock ends where it begins.
pub fn covers_dock(frame: ScreenRect, dock: ScreenRect) -> bool {
    !frame.is_empty()
        && !dock.is_empty()
        && frame.x < dock.right()
        && frame.right() > dock.x
        && frame.y < dock.bottom()
        && frame.bottom() > dock.y
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A delay chosen in Settings, for the tests about waiting at the edge.
    const DELAY: Duration = ms(150);

    fn input(mode: DockHideMode) -> VisibilityInput {
        VisibilityInput {
            mode,
            reveal_delay: DELAY,
            ..VisibilityInput::default()
        }
    }

    #[test]
    fn never_keeps_the_dock_and_its_strip_and_wants_no_edge_strip() {
        let mut v = DockVisibility::new();
        let state = v.update(input(DockHideMode::Never), ms(0));
        assert_eq!(
            state,
            VisibilityState {
                shown: true,
                edge_trigger: false,
                wake_at: None
            }
        );
        assert!(DockHideMode::Never.reserves());
        assert!(!DockHideMode::Always.reserves());
        assert!(!DockHideMode::WhenCovered.reserves());
        let covered = VisibilityInput {
            covered: true,
            ..input(DockHideMode::Never)
        };
        assert!(
            v.update(covered, ms(5_000)).shown,
            "a window under a kept Dock changes nothing"
        );
    }

    #[test]
    fn a_window_on_its_way_to_a_hidden_dock_brings_it_and_keeps_it_until_it_is_in() {
        for mode in [DockHideMode::Always, DockHideMode::WhenCovered] {
            let mut v = DockVisibility::new();
            let covered = VisibilityInput {
                covered: true,
                ..input(mode)
            };
            let receiving = VisibilityInput {
                receiving: true,
                ..covered
            };
            v.update(covered, ms(0));
            assert!(!v.update(covered, HIDE_DELAY).shown);
            assert!(v.update(receiving, ms(1_000)).shown, "at once, no delay");
            assert!(v.update(receiving, ms(5_000)).shown);
            assert!(v.update(covered, ms(5_001)).shown, "it lingers a moment");
            assert!(!v.update(covered, ms(5_001) + HIDE_DELAY).shown);
            // A game or a video keeps its display to itself.
            let game = VisibilityInput {
                full_screen: true,
                ..receiving
            };
            assert!(!v.update(game, ms(9_000)).shown);
        }
    }

    #[test]
    fn always_hides_once_the_pointer_has_left_and_comes_back_after_resting_at_the_edge() {
        let mut v = DockVisibility::new();
        let mode = input(DockHideMode::Always);
        let first = v.update(mode, ms(0));
        assert!(first.shown && first.edge_trigger);
        assert_eq!(first.wake_at, Some(HIDE_DELAY), "it hides after the delay");
        assert!(v.update(mode, ms(100)).shown);
        let hidden = v.update(mode, HIDE_DELAY);
        assert!(!hidden.shown && hidden.edge_trigger && hidden.wake_at.is_none());

        // Passing over the edge is not enough; resting there is.
        let edge = VisibilityInput {
            at_edge: true,
            ..mode
        };
        let t = ms(1_000);
        let waiting = v.update(edge, t);
        assert!(!waiting.shown);
        assert_eq!(waiting.wake_at, Some(t + DELAY));
        assert!(!v.update(mode, t + ms(50)).shown, "left the edge in time");
        assert!(
            !v.update(edge, t + ms(60)).shown,
            "a new rest starts a new delay"
        );
        assert!(!v.update(edge, t + ms(60) + DELAY - ms(1)).shown);
        assert!(v.update(edge, t + ms(60) + DELAY).shown);
    }

    #[test]
    fn with_no_delay_touching_the_edge_brings_the_dock_back_at_once() {
        let mut v = DockVisibility::new();
        let mode = VisibilityInput {
            reveal_delay: Duration::ZERO,
            ..input(DockHideMode::Always)
        };
        v.update(mode, ms(0));
        assert!(!v.update(mode, HIDE_DELAY).shown);
        let edge = VisibilityInput {
            at_edge: true,
            ..mode
        };
        let state = v.update(edge, ms(1_000));
        assert!(state.shown && state.wake_at.is_none(), "no wait at all");
        // Near the edge without touching it is not enough, even with no delay.
        let mut v = DockVisibility::new();
        v.update(mode, ms(0));
        v.update(mode, HIDE_DELAY);
        let near = VisibilityInput {
            near_edge: true,
            ..mode
        };
        assert!(!v.update(near, ms(1_000)).shown);
        // Settings' default is no delay.
        assert_eq!(VisibilityInput::default().reveal_delay, Duration::ZERO);
    }

    #[test]
    fn slipping_just_off_the_edge_keeps_the_wait_and_moving_away_ends_it() {
        let mut v = DockVisibility::new();
        let mode = input(DockHideMode::Always);
        v.update(mode, ms(0));
        v.update(mode, HIDE_DELAY);
        let edge = VisibilityInput {
            at_edge: true,
            ..mode
        };
        let near = VisibilityInput {
            near_edge: true,
            ..mode
        };
        let t = ms(1_000);
        assert_eq!(v.update(edge, t).wake_at, Some(t + DELAY));
        assert!(
            !v.update(near, t + ms(40)).shown,
            "slipped off: still waiting"
        );
        assert!(
            v.update(near, t + DELAY).shown,
            "the wait ran out near the edge"
        );

        // Near the edge without having reached it starts nothing.
        let mut v = DockVisibility::new();
        v.update(mode, ms(0));
        v.update(mode, HIDE_DELAY);
        let waiting = v.update(near, t);
        assert!(!waiting.shown && waiting.wake_at.is_none());
        // Moving away cancels a wait that had started.
        v.update(edge, t + ms(10));
        assert!(!v.update(mode, t + ms(20)).shown);
        assert!(!v.update(near, t + ms(10) + DELAY).shown);
    }

    #[test]
    fn the_pointer_on_the_dock_or_the_edge_or_a_menu_keeps_it() {
        let mode = input(DockHideMode::Always);
        for holding in [
            VisibilityInput {
                over_dock: true,
                ..mode
            },
            VisibilityInput {
                at_edge: true,
                ..mode
            },
            VisibilityInput {
                near_edge: true,
                ..mode
            },
            VisibilityInput {
                engaged: true,
                ..mode
            },
        ] {
            let mut v = DockVisibility::new();
            for t in [0, 500, 5_000] {
                let state = v.update(holding, ms(t));
                assert!(
                    state.shown && state.wake_at.is_none(),
                    "{holding:?} at {t} ms"
                );
            }
            // Let go: it waits the delay again from that moment.
            assert!(v.update(mode, ms(6_000)).shown);
            assert!(!v.update(mode, ms(6_000) + HIDE_DELAY).shown);
        }
    }

    #[test]
    fn coming_back_onto_a_dock_sliding_away_brings_it_back_at_once() {
        let mut v = DockVisibility::new();
        let mode = input(DockHideMode::Always);
        v.update(mode, ms(0));
        assert!(!v.update(mode, HIDE_DELAY).shown);
        let back = VisibilityInput {
            over_dock: true,
            ..mode
        };
        assert!(v.update(back, HIDE_DELAY + ms(30)).shown);
    }

    #[test]
    fn when_covered_hides_only_while_a_window_lies_over_the_dock() {
        let mut v = DockVisibility::new();
        let mode = input(DockHideMode::WhenCovered);
        let free = v.update(mode, ms(0));
        assert!(free.shown && !free.edge_trigger && free.wake_at.is_none());
        let covered = VisibilityInput {
            covered: true,
            ..mode
        };
        let waiting = v.update(covered, ms(1_000));
        assert!(waiting.shown && waiting.edge_trigger);
        assert!(!v.update(covered, ms(1_000) + HIDE_DELAY).shown);
        // The edge brings it back over the window, as in `Always`.
        let edge = VisibilityInput {
            at_edge: true,
            ..covered
        };
        v.update(edge, ms(3_000));
        assert!(v.update(edge, ms(3_000) + DELAY).shown);
        // The window goes: the Dock is back for good, at once.
        let mut v = DockVisibility::new();
        v.update(covered, ms(0));
        v.update(covered, HIDE_DELAY);
        assert!(!v.shown());
        let state = v.update(mode, ms(2_000));
        assert!(state.shown && !state.edge_trigger);
    }

    #[test]
    fn full_screen_hides_the_dock_in_every_mode_with_no_edge_strip() {
        for mode in DockHideMode::ALL {
            let mut v = DockVisibility::new();
            let full = VisibilityInput {
                full_screen: true,
                at_edge: true,
                over_dock: true,
                ..input(mode)
            };
            let state = v.update(full, ms(0));
            assert_eq!(
                state,
                VisibilityState {
                    shown: false,
                    edge_trigger: false,
                    wake_at: None
                },
                "{mode:?}"
            );
            // A menu that was open stays usable.
            let engaged = VisibilityInput {
                engaged: true,
                ..full
            };
            assert!(v.update(engaged, ms(10)).shown, "{mode:?}");
            // Leaving full screen restores the mode's own rule.
            let after = v.update(input(mode), ms(20));
            assert!(
                after.shown,
                "{mode:?}: it comes back, then hides by its own rule"
            );
        }
    }

    #[test]
    fn the_slide_starts_at_once_never_passes_the_edge_and_settles_still() {
        let mut slide = DockSlide::shown();
        assert!(
            slide.settled() && !slide.step(1.0 / 120.0),
            "a Dock at rest asks for nothing"
        );
        slide.set_hidden(true);
        assert!(slide.is_hidden());
        let mut frames = 0;
        let mut last = 0.0;
        while slide.step(1.0 / 120.0) {
            frames += 1;
            assert!(slide.value() >= last && slide.value() <= 1.0);
            last = slide.value();
            assert!(frames < 120, "settles within a second");
        }
        assert!(
            frames > 20 && frames < 70,
            "about a third of a second: {frames} frames"
        );
        assert_eq!(slide.value(), 1.0);
        assert!(slide.settled());
        // Turning back mid-way reverses smoothly from where it is.
        slide.set_hidden(false);
        for _ in 0..6 {
            slide.step(1.0 / 120.0);
        }
        let mid = slide.value();
        assert!(mid > 0.0 && mid < 1.0);
        slide.set_hidden(true);
        slide.step(1.0 / 120.0);
        assert!(slide.value() <= 1.0);
        // Long stalls (a busy frame) never jump past the end.
        let mut slide = DockSlide::shown();
        slide.set_hidden(true);
        slide.step(0.5);
        assert!((0.0..=1.0).contains(&slide.value()));
    }

    #[test]
    fn coming_back_is_quicker_than_going_and_nearly_there_in_150_ms() {
        let frames_to_settle = |hidden: bool| {
            let mut slide = if hidden {
                DockSlide::shown()
            } else {
                DockSlide::hidden()
            };
            slide.set_hidden(hidden);
            let mut frames = 0;
            while slide.step(1.0 / 120.0) {
                frames += 1;
            }
            frames
        };
        let (going, coming) = (frames_to_settle(true), frames_to_settle(false));
        assert!(
            coming < going && coming <= 36,
            "back in {coming} frames, away in {going}"
        );

        let mut slide = DockSlide::hidden();
        slide.set_hidden(false);
        for _ in 0..18 {
            slide.step(1.0 / 120.0);
        }
        assert!(
            slide.value() < 0.05,
            "under 5% of the way left after 150 ms: {}",
            slide.value()
        );
    }

    #[test]
    fn full_screen_means_covering_the_display_without_being_maximized() {
        let monitor = ScreenRect::new(1920, 0, 2560, 1440);
        let game = ScreenRect::new(1920, 0, 2560, 1440);
        assert!(is_full_screen(game, false, monitor));
        // A maximized window reaches past every edge by its invisible borders.
        let maximized = ScreenRect::new(1912, -8, 2576, 1456);
        assert!(!is_full_screen(maximized, true, monitor));
        assert!(!is_full_screen(
            ScreenRect::new(1920, 0, 2560, 1400),
            false,
            monitor
        ));
        assert!(!is_full_screen(game, false, ScreenRect::default()));
    }

    /// The user's two displays: the main one, and a smaller one to its left.
    const MAIN: ScreenRect = ScreenRect::new(0, 0, 1920, 1080);
    const LEFT: ScreenRect = ScreenRect::new(-1366, 0, 1366, 768);

    const fn app(id: isize, rect: ScreenRect) -> FullScreenCandidate {
        FullScreenCandidate {
            id,
            rect,
            maximized: false,
            shown: true,
        }
    }

    /// What each display says, given what is in front and what filled each one before.
    fn each(
        front: Option<FullScreenCandidate>,
        previous: [Option<FullScreenCandidate>; 2],
    ) -> [Option<isize>; 2] {
        [
            full_screen_on(MAIN, front, previous[0]),
            full_screen_on(LEFT, front, previous[1]),
        ]
    }

    #[test]
    fn a_full_screen_app_hides_only_its_own_display() {
        let game = app(1, MAIN);
        assert_eq!(each(Some(game), [None, None]), [Some(1), None]);
        let video = app(2, LEFT);
        assert_eq!(each(Some(video), [None, None]), [None, Some(2)]);
    }

    #[test]
    fn a_full_screen_window_over_two_displays_hides_both() {
        let span = app(3, ScreenRect::new(-1366, 0, 1366 + 1920, 1080));
        assert_eq!(each(Some(span), [None, None]), [Some(3), Some(3)]);
    }

    #[test]
    fn a_video_left_full_screen_keeps_its_display_while_the_user_works_on_the_other() {
        let video = app(2, MAIN);
        let editor = app(4, ScreenRect::new(-1300, 40, 900, 600));
        assert_eq!(each(Some(editor), [Some(video), None]), [Some(2), None]);
        // Mako or the desktop in front: nothing changes.
        assert_eq!(each(None, [Some(video), None]), [Some(2), None]);
        // Another app comes forward over the video: its display is free again.
        let browser = app(5, ScreenRect::new(200, 100, 1200, 800));
        assert_eq!(each(Some(browser), [Some(video), None]), [None, None]);
    }

    #[test]
    fn a_full_screen_app_that_leaves_full_screen_or_goes_frees_its_display() {
        let mut video = app(2, LEFT);
        video.rect = ScreenRect::new(-1200, 100, 800, 500);
        assert_eq!(each(None, [None, Some(video)]), [None, None]);
        let gone = FullScreenCandidate {
            shown: false,
            ..app(2, LEFT)
        };
        assert_eq!(each(None, [None, Some(gone)]), [None, None]);
    }

    #[test]
    fn a_maximized_window_is_no_full_screen_app_on_any_display() {
        let maximized = FullScreenCandidate {
            maximized: true,
            ..app(6, ScreenRect::new(-8, -8, 1936, 1096))
        };
        assert_eq!(each(Some(maximized), [None, None]), [None, None]);
    }

    #[test]
    fn a_window_covers_the_dock_by_overlapping_it_not_by_touching_it() {
        let dock = ScreenRect::new(600, 1340, 720, 90);
        assert!(covers_dock(ScreenRect::new(0, 0, 1920, 1380), dock));
        assert!(covers_dock(ScreenRect::new(1200, 1300, 400, 100), dock));
        assert!(
            !covers_dock(ScreenRect::new(0, 0, 1920, 1340), dock),
            "ends where it begins"
        );
        assert!(
            !covers_dock(ScreenRect::new(0, 1340, 600, 90), dock),
            "beside it"
        );
        assert!(!covers_dock(ScreenRect::default(), dock));
    }
}
