//! Where an app's new window opens, and which windows "one app at a time" puts away, without a
//! window or a system call.
//!
//! - [`WindowPreferences`]: Settings → Desktop & Dock → Windows.
//! - [`new_window_verdict`]: whether a window seen for the first time is an app's main window Mako
//!   may center: never a dialog, popup, tooltip, splash, tool palette, Mako's own window, a window
//!   torn out of another under the pointer, or a game covering its display.
//! - [`new_window_rect`]: where it goes: in the middle of the work area with the margin of
//!   `Ctrl+Alt+C`, at the app's size or at Mako's, a step down and right of another window that is
//!   already there (as macOS cascades new windows).
//! - [`windows_to_put_away`] and [`OneAppWatch`]: one app at a time, as the single-application
//!   mode of the Mac: bringing an app forward minimizes the other apps' windows on its display.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::window::{ScreenRect, WindowId};

// ---- Preferences ---------------------------------------------------------------------------

/// The size a centered new window gets.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewWindowSize {
    /// The size the app gives it, up to Mako's for that display: a window larger than that
    /// share (one sized for a larger display) is brought down to it.
    #[default]
    App,
    /// A share of the work area, [`WindowPreferences::size_percent`].
    Mako,
}

impl NewWindowSize {
    pub const ALL: [Self; 2] = [Self::App, Self::Mako];
}

/// `Settings → Desktop & Dock → Windows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPreferences {
    /// An app's new main window opens in the middle of the display it appeared on.
    pub center_new: bool,
    pub new_size: NewWindowSize,
    /// How wide Mako's size is, in percent of the work area. It is 6 points higher than wide, as
    /// `Ctrl+Alt+C` makes a maximized window (72% by 78%).
    pub size_percent: u8,
    /// Windows that open maximized are centered too (the app's choice is kept otherwise).
    pub center_maximized: bool,
    /// Bringing an app forward minimizes the other apps' windows on its display.
    pub one_app: bool,
    /// Only when the app is opened or brought forward from the Dock.
    pub one_app_dock_only: bool,
}

impl Default for WindowPreferences {
    fn default() -> Self {
        Self {
            center_new: false,
            new_size: NewWindowSize::App,
            size_percent: Self::DEFAULT_SIZE_PERCENT,
            center_maximized: false,
            one_app: false,
            one_app_dock_only: false,
        }
    }
}

impl WindowPreferences {
    pub const MIN_SIZE_PERCENT: u8 = 50;
    pub const MAX_SIZE_PERCENT: u8 = 94;
    pub const DEFAULT_SIZE_PERCENT: u8 = 72;

    #[must_use]
    pub fn sanitize(self) -> Self {
        Self {
            size_percent: self
                .size_percent
                .clamp(Self::MIN_SIZE_PERCENT, Self::MAX_SIZE_PERCENT),
            ..self
        }
    }
}

// ---- New windows ---------------------------------------------------------------------------

/// What can be read of a window when it first appears.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewWindowFacts {
    /// A title bar (`WS_CAPTION`).
    pub caption: bool,
    /// Edges that resize it (`WS_THICKFRAME`).
    pub resizable: bool,
    /// A minimize button: an app's main window has one, a dialog does not.
    pub minimizable: bool,
    pub child: bool,
    /// It has an owner: a dialog, a palette or a tool of another window.
    pub owned: bool,
    /// A tool window, kept off the taskbar and the Dock.
    pub tool: bool,
    /// It never takes the keyboard (`WS_EX_NOACTIVATE`): an overlay or a notification.
    pub no_activate: bool,
    /// Always on top.
    pub topmost: bool,
    /// The system's dialog class (`#32770`).
    pub dialog_class: bool,
    /// A window of the Windows shell or of Mako (desktop, taskbars, Dock, overlays).
    pub shell_window: bool,
    pub minimized: bool,
    pub maximized: bool,
    /// It covers its whole display: a full-screen app or a game.
    pub covers_display: bool,
    /// A mouse button is down: a window torn out of another (a browser tab) follows the pointer.
    pub pointer_held: bool,
    /// Its size on screen, in pixels.
    pub width: i32,
    pub height: i32,
}

/// What Mako does with a window seen for the first time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewWindowVerdict {
    /// Not an app's main window, or the preferences leave it where the app put it.
    Leave,
    /// Centered on its display.
    Center,
    /// It opened maximized and those are centered too: restored, then centered.
    Unmaximize,
}

/// Smaller than this, a window with a title bar is a splash or a little panel, not a main window.
pub const MIN_NEW_WINDOW_WIDTH: i32 = 240;
pub const MIN_NEW_WINDOW_HEIGHT: i32 = 160;

/// Whether a window seen for the first time is an app's main window Mako centers.
pub fn new_window_verdict(facts: &NewWindowFacts, prefs: &WindowPreferences) -> NewWindowVerdict {
    let f = facts;
    if !prefs.center_new {
        return NewWindowVerdict::Leave;
    }
    // Dialogs, popups, tooltips, palettes, overlays, and what the shell and Mako show.
    if f.child
        || f.owned
        || f.tool
        || f.no_activate
        || f.topmost
        || f.dialog_class
        || f.shell_window
        || f.minimized
    {
        return NewWindowVerdict::Leave;
    }
    // An app's main window has a title bar, resizes and minimizes: a splash or a fixed panel
    // does not.
    if !f.caption || !f.resizable || !f.minimizable {
        return NewWindowVerdict::Leave;
    }
    // A tab being dragged out stays under the pointer.
    if f.pointer_held {
        return NewWindowVerdict::Leave;
    }
    if f.maximized {
        return if prefs.center_maximized {
            NewWindowVerdict::Unmaximize
        } else {
            NewWindowVerdict::Leave
        };
    }
    if f.covers_display {
        return NewWindowVerdict::Leave;
    }
    if f.width < MIN_NEW_WINDOW_WIDTH || f.height < MIN_NEW_WINDOW_HEIGHT {
        return NewWindowVerdict::Leave;
    }
    NewWindowVerdict::Center
}

/// Mako's size for a window inside `inner` (the work area less its margin): a share of the
/// display, so that it fits a small display as it fits a large one.
pub(crate) fn mako_size(inner: ScreenRect, percent: u8) -> (i32, i32) {
    let percent = percent.clamp(
        WindowPreferences::MIN_SIZE_PERCENT,
        WindowPreferences::MAX_SIZE_PERCENT,
    );
    let wide = f32::from(percent) / 100.0;
    let high = (wide + 0.06).min(1.0);
    (
        (inner.width as f32 * wide).round() as i32,
        (inner.height as f32 * high).round() as i32,
    )
}

/// A `width` by `height` rectangle in the middle of `inner`.
pub(crate) const fn centered_in(inner: ScreenRect, width: i32, height: i32) -> ScreenRect {
    ScreenRect::new(
        inner.x + (inner.width - width) / 2,
        inner.y + (inner.height - height) / 2,
        width,
        height,
    )
}

/// Where a new window goes, as it is seen on screen (without Windows' invisible borders).
///
/// - `work_area`: its display's, without the menu bar.
/// - `current`: where the app put it; its size is kept unless Mako's is chosen.
/// - `from_maximized`: it opened maximized, so it has no size of its own to keep.
/// - `gap_px`: the margin of `Ctrl+Alt+C` at the display's scale.
/// - `cascade_px`: how far down and right it steps off a window already there.
/// - `taken`: the other windows on that display.
pub fn new_window_rect(
    work_area: ScreenRect,
    current: ScreenRect,
    prefs: &WindowPreferences,
    from_maximized: bool,
    gap_px: i32,
    cascade_px: i32,
    taken: &[ScreenRect],
) -> ScreenRect {
    let g = gap_px.max(0);
    let inner = ScreenRect::new(
        work_area.x + g,
        work_area.y + g,
        (work_area.width - g * 2).max(160),
        (work_area.height - g * 2).max(120),
    );
    let (share_w, share_h) = mako_size(inner, prefs.size_percent);
    let (width, height) = if prefs.new_size == NewWindowSize::Mako || from_maximized {
        (share_w, share_h)
    } else {
        (current.width.min(share_w), current.height.min(share_h))
    };
    let mut rect = centered_in(inner, width, height);
    let step = cascade_px.max(1);
    for _ in 0..16 {
        let there = taken
            .iter()
            .any(|t| (t.x - rect.x).abs() <= 4 && (t.y - rect.y).abs() <= 4);
        if !there {
            break;
        }
        let next = ScreenRect::new(rect.x + step, rect.y + step, rect.width, rect.height);
        if next.right() > inner.right() || next.bottom() > inner.bottom() {
            break;
        }
        rect = next;
    }
    rect
}

// ---- One app at a time ---------------------------------------------------------------------

/// A window on screen, as "one app at a time" weighs it.
#[derive(Debug, Clone, Copy)]
pub struct OpenWindow<'a> {
    pub id: WindowId,
    /// Its app (`WindowInfo::app_id`).
    pub app: &'a str,
    /// The display it is on (its monitor handle).
    pub display: isize,
    /// One the Dock lists: an app's own window on screen, not a dialog, a popup, a tool window,
    /// nor one of Mako's (`policy::should_show_in_dock`).
    pub listed: bool,
    pub minimized: bool,
    /// Always on top: it stays (a picture in picture, a pinned note).
    pub topmost: bool,
    /// It has a minimize button.
    pub minimizable: bool,
}

/// The windows minimized when `app` comes forward with its window on `display`: the other apps'
/// own windows on that display. Windows pinned on top, those without a minimize button, those
/// already minimized and those on other displays stay; an app's dialogs go with their window.
pub fn windows_to_put_away(app: &str, display: isize, windows: &[OpenWindow<'_>]) -> Vec<WindowId> {
    windows
        .iter()
        .filter(|w| {
            w.listed
                && !w.minimized
                && !w.topmost
                && w.minimizable
                && w.display == display
                && !w.app.eq_ignore_ascii_case(app)
        })
        .map(|w| w.id)
        .collect()
}

/// How long after a click in the Dock the app it opened may take to come forward (an app that
/// starts can take a while to show its window).
pub const DOCK_OPEN_WAIT: Duration = Duration::from_secs(20);

/// Follows the app in front and says when the others are put away.
#[derive(Debug, Default)]
pub struct OneAppWatch {
    /// The app in front and the display of its window, once one was seen.
    front: Option<(String, isize)>,
    /// The app last opened or brought forward from the Dock, and when.
    from_dock: Option<(String, Instant)>,
}

impl OneAppWatch {
    /// A click in the Dock on `app`. One that `minimizes` it (it was in front) brings nothing
    /// forward, so the other apps' windows stay, and an earlier click no longer counts.
    pub fn dock_clicked(&mut self, app: &str, minimizes: bool, now: Instant) {
        self.from_dock = (!minimizes).then(|| (app.to_owned(), now));
    }

    /// `app` is in front, its window on `display`: whether the other apps' windows there are put
    /// away now. Only a change counts (another app, or the same on another display) or the
    /// Dock's bringing it forward; what was in front when Mako started, or when the mode was
    /// turned on, is left as it is.
    pub fn front(
        &mut self,
        app: &str,
        display: isize,
        prefs: &WindowPreferences,
        now: Instant,
    ) -> bool {
        let first = self.front.is_none();
        let changed = self
            .front
            .as_ref()
            .is_none_or(|(was, on)| !was.eq_ignore_ascii_case(app) || *on != display);
        if changed {
            self.front = Some((app.to_owned(), display));
        }
        let mut from_dock = false;
        if let Some((opened, at)) = &self.from_dock {
            let fresh = now.saturating_duration_since(*at) <= DOCK_OPEN_WAIT;
            if fresh && opened.eq_ignore_ascii_case(app) {
                from_dock = true;
                self.from_dock = None;
            } else if !fresh {
                self.from_dock = None;
            }
        }
        if !prefs.one_app {
            self.from_dock = None;
            return false;
        }
        if prefs.one_app_dock_only {
            from_dock
        } else {
            (changed && !first) || from_dock
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiling::{TileAction, compute_tile_rect};

    fn on() -> WindowPreferences {
        WindowPreferences {
            center_new: true,
            ..WindowPreferences::default()
        }
    }

    /// A browser's or an editor's main window, just shown.
    fn main_window() -> NewWindowFacts {
        NewWindowFacts {
            caption: true,
            resizable: true,
            minimizable: true,
            width: 1200,
            height: 800,
            ..NewWindowFacts::default()
        }
    }

    #[test]
    fn an_apps_main_window_is_centered_once_the_switch_is_on() {
        assert_eq!(new_window_verdict(&main_window(), &on()), NewWindowVerdict::Center);
        assert_eq!(
            new_window_verdict(&main_window(), &WindowPreferences::default()),
            NewWindowVerdict::Leave,
            "off by default"
        );
    }

    #[test]
    fn dialogs_popups_tools_splashes_and_mako_are_left_alone() {
        type Case = (&'static str, fn(&mut NewWindowFacts));
        let cases: [Case; 14] = [
            ("owned dialog", |f| f.owned = true),
            ("dialog class", |f| f.dialog_class = true),
            ("child", |f| f.child = true),
            ("tool palette", |f| f.tool = true),
            ("overlay", |f| f.no_activate = true),
            ("pinned on top", |f| f.topmost = true),
            ("shell or Mako", |f| f.shell_window = true),
            ("minimized", |f| f.minimized = true),
            ("popup without a title bar", |f| f.caption = false),
            ("fixed size", |f| f.resizable = false),
            ("no minimize button", |f| f.minimizable = false),
            ("tab torn out under the pointer", |f| f.pointer_held = true),
            ("full screen game", |f| f.covers_display = true),
            ("splash", |f| {
                f.width = 400;
                f.height = 120;
            }),
        ];
        for (what, make) in cases {
            let mut facts = main_window();
            make(&mut facts);
            assert_eq!(new_window_verdict(&facts, &on()), NewWindowVerdict::Leave, "{what}");
        }
    }

    #[test]
    fn a_window_opened_maximized_stays_unless_asked() {
        let facts = NewWindowFacts {
            maximized: true,
            covers_display: true,
            ..main_window()
        };
        assert_eq!(new_window_verdict(&facts, &on()), NewWindowVerdict::Leave);
        let prefs = WindowPreferences {
            center_maximized: true,
            ..on()
        };
        assert_eq!(new_window_verdict(&facts, &prefs), NewWindowVerdict::Unmaximize);
    }

    const WORK: ScreenRect = ScreenRect::new(0, 30, 1920, 1010);

    #[test]
    fn the_apps_size_is_kept_and_put_in_the_middle_inside_the_margin() {
        let app = ScreenRect::new(100, 100, 1000, 700);
        let rect = new_window_rect(WORK, app, &on(), false, 8, 26, &[]);
        assert_eq!((rect.width, rect.height), (1000, 700));
        assert_eq!(rect.x - WORK.x, WORK.right() - rect.right(), "as far from both sides");
        assert!((rect.y - WORK.y - (WORK.bottom() - rect.bottom())).abs() <= 1);

        let huge = ScreenRect::new(0, 0, 3000, 2000);
        let rect = new_window_rect(WORK, huge, &on(), false, 8, 26, &[]);
        assert_eq!(
            rect,
            compute_tile_rect(TileAction::Center, WORK, WORK, 8),
            "brought down to the share of the display"
        );
    }

    #[test]
    fn the_size_follows_the_display() {
        // A window the app sized for a large display, opening on a 1366 by 768 one.
        let small = ScreenRect::new(0, 30, 1366, 738);
        let app = ScreenRect::new(0, 0, 1280, 720);
        let rect = new_window_rect(small, app, &on(), false, 8, 26, &[]);
        assert_eq!((rect.width, rect.height), (972, 563));
        assert!(rect.x > small.x + 8 && rect.right() < small.right() - 8);
        // The same window fits a large display as it is.
        let rect = new_window_rect(WORK, app, &on(), false, 8, 26, &[]);
        assert_eq!((rect.width, rect.height), (1280, 720));
        // Mako's size is the same share on both.
        let prefs = WindowPreferences {
            new_size: NewWindowSize::Mako,
            ..on()
        };
        let rect = new_window_rect(small, app, &prefs, false, 8, 26, &[]);
        assert_eq!((rect.width, rect.height), (972, 563));
    }

    #[test]
    fn makos_size_is_the_one_ctrl_alt_c_gives_a_maximized_window() {
        let prefs = WindowPreferences {
            new_size: NewWindowSize::Mako,
            ..on()
        };
        let app = ScreenRect::new(100, 100, 640, 480);
        let rect = new_window_rect(WORK, app, &prefs, false, 8, 26, &[]);
        assert_eq!(rect, compute_tile_rect(TileAction::Center, WORK, WORK, 8));

        let small = WindowPreferences {
            size_percent: 50,
            ..prefs
        };
        let rect = new_window_rect(WORK, app, &small, false, 8, 26, &[]);
        assert_eq!((rect.width, rect.height), (952, 557));

        // A window that opened maximized has no size of its own: it gets Mako's.
        let rect = new_window_rect(WORK, WORK, &on(), true, 8, 26, &[]);
        assert_eq!(rect, compute_tile_rect(TileAction::Center, WORK, WORK, 8));
    }

    #[test]
    fn a_second_window_steps_down_and_right_off_the_first() {
        let app = ScreenRect::new(100, 100, 1000, 700);
        let first = new_window_rect(WORK, app, &on(), false, 8, 26, &[]);
        let second = new_window_rect(WORK, app, &on(), false, 8, 26, &[first]);
        assert_eq!((second.x, second.y), (first.x + 26, first.y + 26));
        let third = new_window_rect(WORK, app, &on(), false, 8, 26, &[second, first]);
        assert_eq!((third.x, third.y), (first.x + 52, first.y + 52));
        // One as large as the share at 94% has nowhere to step to and stays in the middle.
        let wide = WindowPreferences {
            size_percent: WindowPreferences::MAX_SIZE_PERCENT,
            new_size: NewWindowSize::Mako,
            ..on()
        };
        let a = new_window_rect(WORK, app, &wide, false, 8, 26, &[]);
        assert_eq!(new_window_rect(WORK, app, &wide, false, 8, 26, &[a]), a);
    }

    #[test]
    fn the_size_percent_is_kept_within_its_range() {
        let wild = WindowPreferences {
            size_percent: 3,
            ..WindowPreferences::default()
        };
        assert_eq!(wild.sanitize().size_percent, WindowPreferences::MIN_SIZE_PERCENT);
        let wild = WindowPreferences {
            size_percent: 200,
            ..WindowPreferences::default()
        };
        assert_eq!(wild.sanitize().size_percent, WindowPreferences::MAX_SIZE_PERCENT);
    }

    #[test]
    fn preferences_saved_before_they_existed_read_as_off() {
        let prefs: WindowPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs, WindowPreferences::default());
        assert!(!prefs.center_new && !prefs.one_app);
        let prefs: WindowPreferences =
            serde_json::from_str(r#"{"center_new":true,"new_size":"mako"}"#).unwrap();
        assert!(prefs.center_new);
        assert_eq!(prefs.new_size, NewWindowSize::Mako);
        assert_eq!(prefs.size_percent, WindowPreferences::DEFAULT_SIZE_PERCENT);
    }

    fn window(id: u64, app: &'static str, display: isize) -> OpenWindow<'static> {
        OpenWindow {
            id: WindowId(id),
            app,
            display,
            listed: true,
            minimized: false,
            topmost: false,
            minimizable: true,
        }
    }

    #[test]
    fn only_the_other_apps_windows_on_that_display_are_put_away() {
        let windows = [
            window(1, "browser", 1),
            window(2, "editor", 1),
            window(3, "Editor", 1),
            window(4, "player", 2),
            OpenWindow {
                topmost: true,
                ..window(5, "notes", 1)
            },
            OpenWindow {
                minimized: true,
                ..window(6, "mail", 1)
            },
            OpenWindow {
                listed: false,
                ..window(7, "chat", 1)
            },
            OpenWindow {
                minimizable: false,
                ..window(8, "panel", 1)
            },
            window(9, "terminal", 1),
        ];
        assert_eq!(
            windows_to_put_away("editor", 1, &windows),
            vec![WindowId(1), WindowId(9)]
        );
        assert_eq!(windows_to_put_away("player", 2, &windows), Vec::<WindowId>::new());
    }

    fn one_app(dock_only: bool) -> WindowPreferences {
        WindowPreferences {
            one_app: true,
            one_app_dock_only: dock_only,
            ..WindowPreferences::default()
        }
    }

    #[test]
    fn switching_apps_puts_the_others_away_but_not_what_was_in_front_at_the_start() {
        let now = Instant::now();
        let prefs = one_app(false);
        let mut watch = OneAppWatch::default();
        assert!(!watch.front("browser", 1, &prefs, now), "the first app seen");
        assert!(!watch.front("browser", 1, &prefs, now), "no change");
        assert!(watch.front("editor", 1, &prefs, now));
        assert!(!watch.front("EDITOR", 1, &prefs, now));
        assert!(watch.front("editor", 2, &prefs, now), "moved to another display");
        assert!(!watch.front("browser", 1, &WindowPreferences::default(), now), "off");
        assert!(!watch.front("editor", 1, &WindowPreferences::default(), now), "off");
    }

    #[test]
    fn dock_only_waits_for_a_click_in_the_dock() {
        let now = Instant::now();
        let prefs = one_app(true);
        let mut watch = OneAppWatch::default();
        assert!(!watch.front("browser", 1, &prefs, now));
        assert!(!watch.front("editor", 1, &prefs, now), "brought forward otherwise");
        watch.dock_clicked("player", false, now);
        assert!(!watch.front("browser", 1, &prefs, now), "another app came first");
        assert!(watch.front("player", 1, &prefs, now + Duration::from_secs(3)));
        assert!(!watch.front("player", 1, &prefs, now), "once per click");
        // Clicking the app already in front puts the others away too.
        watch.dock_clicked("player", false, now);
        assert!(watch.front("player", 1, &prefs, now));
        // An app that never came forward is forgotten.
        watch.dock_clicked("mail", false, now);
        assert!(!watch.front("mail", 1, &prefs, now + DOCK_OPEN_WAIT + Duration::from_secs(1)));
    }

    #[test]
    fn a_dock_click_that_minimizes_the_app_in_front_leaves_the_others() {
        let now = Instant::now();
        for dock_only in [false, true] {
            let prefs = one_app(dock_only);
            let mut watch = OneAppWatch::default();
            watch.front("browser", 1, &prefs, now);
            // Opened from the Dock, then clicked again before it was seen in front.
            watch.dock_clicked("browser", false, now);
            watch.dock_clicked("browser", true, now);
            assert!(!watch.front("browser", 1, &prefs, now), "dock only: {dock_only}");
        }
    }

    #[test]
    fn a_dock_click_counts_when_switching_anyway() {
        let now = Instant::now();
        let prefs = one_app(false);
        let mut watch = OneAppWatch::default();
        watch.dock_clicked("browser", false, now);
        assert!(watch.front("browser", 1, &prefs, now), "the Dock asked, even the first time");
        assert!(watch.front("editor", 1, &prefs, now));
    }
}
