//! Where the shell's bars sit on a monitor, given what Windows reserves there, and which
//! displays have a Dock.

use crate::i18n::SettingsStrings;
use serde::{Deserialize, Serialize};

use crate::window::{MonitorMetrics, ScreenRect};

/// Which edge of the screen the Dock sits on (`Settings → Desktop & Dock → Position on screen`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    #[default]
    Bottom,
    Left,
    Right,
}

impl DockPosition {
    pub const ALL: [Self; 3] = [Self::Left, Self::Bottom, Self::Right];

    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Left => t.left,
            Self::Bottom => t.bottom,
            Self::Right => t.right,
        }
    }
}

/// Which displays have a Dock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockDisplays {
    /// Only the main display, as on macOS.
    #[default]
    Main,
    /// Every display has its own Dock.
    All,
}

impl DockDisplays {
    pub const ALL: [Self; 2] = [Self::Main, Self::All];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Main => t.main_display,
            Self::All => t.all_displays,
        }
    }
}

/// Which running apps a Dock shows when every display has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockAppsScope {
    /// Every Dock shows every running app.
    #[default]
    AllDisplays,
    /// A Dock shows the apps with a window on its own display. Kept apps show everywhere.
    ThisDisplay,
}

impl DockAppsScope {
    pub const ALL: [Self; 2] = [Self::AllDisplays, Self::ThisDisplay];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::AllDisplays => t.all_displays,
            Self::ThisDisplay => t.this_display,
        }
    }
}

/// Whether a Dock lists only the windows on its own display. With a single Dock it lists
/// them all, whatever the scope says: no app would have a Dock otherwise.
pub fn filters_by_display(displays: DockDisplays, scope: DockAppsScope) -> bool {
    displays == DockDisplays::All && scope == DockAppsScope::ThisDisplay
}

/// The displays (by device name) that get a Dock of their own besides the main one.
pub fn extra_dock_displays<'a>(
    displays: DockDisplays,
    all: impl IntoIterator<Item = (&'a str, bool)>,
) -> Vec<String> {
    if displays == DockDisplays::Main {
        return Vec::new();
    }
    let mut extra: Vec<String> = all
        .into_iter()
        .filter(|(_, primary)| !primary)
        .map(|(device, _)| device.to_owned())
        .collect();
    extra.sort();
    extra.dedup();
    extra
}

/// What to do to go from the Docks running (`running`) to the ones wanted (`wanted`), both by
/// display device name: the ones to start and the ones to stop. A Dock whose display stays is
/// left alone.
pub fn reconcile_docks(running: &[String], wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let start = wanted
        .iter()
        .filter(|device| !running.contains(device))
        .cloned()
        .collect();
    let stop = running
        .iter()
        .filter(|device| !wanted.contains(device))
        .cloned()
        .collect();
    (start, stop)
}

/// The rectangle the Dock sits against for `position` (`Left`, `Bottom`, or `Right`).
///
/// - On `Bottom`: replacing the taskbar anchors to `screen_rect`; otherwise anchors to `work_area`
///   extended downward by the Dock's own reserved appbar strip.
/// - On `Left` / `Right`: starts from `work_area` (respecting the top menu bar, and Windows'
///   taskbar if not replaced), extends down to `screen_rect.bottom()` when replacing the taskbar,
///   and includes the Dock's own reserved left/right appbar strip so the Dock sits *inside* its
///   own strip rather than pushed inward past it.
pub fn dock_anchor_for(
    monitor: MonitorMetrics,
    replace_taskbar: bool,
    own_strip: Option<ScreenRect>,
    position: DockPosition,
) -> ScreenRect {
    match position {
        DockPosition::Bottom => {
            if replace_taskbar {
                return monitor.screen_rect;
            }
            let work = monitor.work_area;
            match own_strip {
                Some(strip) if strip_is_below(work, strip) => {
                    ScreenRect::new(work.x, work.y, work.width, strip.bottom() - work.y)
                }
                _ => work,
            }
        }
        DockPosition::Left => {
            let work = monitor.work_area;
            let bottom = if replace_taskbar {
                monitor.screen_rect.bottom().max(work.bottom())
            } else {
                work.bottom()
            };
            let left = match own_strip {
                Some(strip) if strip_is_left(work, strip) => strip.x,
                _ => work.x,
            };
            ScreenRect::new(left, work.y, work.right() - left, (bottom - work.y).max(1))
        }
        DockPosition::Right => {
            let work = monitor.work_area;
            let bottom = if replace_taskbar {
                monitor.screen_rect.bottom().max(work.bottom())
            } else {
                work.bottom()
            };
            let right = match own_strip {
                Some(strip) if strip_is_right(work, strip) => strip.right(),
                _ => work.right(),
            };
            ScreenRect::new(work.x, work.y, (right - work.x).max(1), (bottom - work.y).max(1))
        }
    }
}

/// The rectangle the Dock sits at the bottom of (its bottom edge is the Dock's floor).
pub fn dock_anchor(
    monitor: MonitorMetrics,
    replace_taskbar: bool,
    own_strip: Option<ScreenRect>,
) -> ScreenRect {
    dock_anchor_for(monitor, replace_taskbar, own_strip, DockPosition::Bottom)
}

/// Whether `strip` lies right below `work` (Windows put the work area's bottom edge on it).
fn strip_is_below(work: ScreenRect, strip: ScreenRect) -> bool {
    !strip.is_empty() && (strip.y - work.bottom()).abs() <= 1 && strip.bottom() > work.bottom()
}

/// Whether `strip` lies directly to the left of `work`.
fn strip_is_left(work: ScreenRect, strip: ScreenRect) -> bool {
    !strip.is_empty() && (strip.right() - work.x).abs() <= 1 && strip.x < work.x
}

/// Whether `strip` lies directly to the right of `work`.
fn strip_is_right(work: ScreenRect, strip: ScreenRect) -> bool {
    !strip.is_empty() && (strip.x - work.right()).abs() <= 1 && strip.right() > work.right()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(work: ScreenRect) -> MonitorMetrics {
        MonitorMetrics {
            screen_rect: ScreenRect::new(0, 0, 1920, 1080),
            work_area: work,
            dpi_scale: 1.0,
        }
    }

    #[test]
    fn replacing_the_taskbar_the_dock_sits_on_the_screens_edge() {
        let m = monitor(ScreenRect::new(0, 0, 1920, 1000));
        assert_eq!(dock_anchor(m, true, None), m.screen_rect);
        assert_eq!(
            dock_anchor(m, true, Some(ScreenRect::new(0, 1000, 1920, 80))),
            m.screen_rect
        );
    }

    #[test]
    fn the_dock_sits_in_the_strip_it_reserved_not_above_it() {
        // Explorer's taskbar (48 px) at the bottom and the Dock's 80 px strip above it.
        let work = ScreenRect::new(0, 0, 1920, 952);
        let strip = ScreenRect::new(0, 952, 1920, 80);
        assert_eq!(
            dock_anchor(monitor(work), false, Some(strip)),
            ScreenRect::new(0, 0, 1920, 1032)
        );
    }

    #[test]
    fn without_its_own_strip_the_dock_sits_on_the_work_area() {
        let work = ScreenRect::new(0, 0, 1920, 1032);
        assert_eq!(dock_anchor(monitor(work), false, None), work);
        // A strip Windows has not applied to the work area yet is ignored.
        let stale = ScreenRect::new(0, 500, 1920, 80);
        assert_eq!(dock_anchor(monitor(work), false, Some(stale)), work);
    }

    #[test]
    fn only_the_main_display_has_a_dock_unless_asked() {
        let all = [(r"\\.\DISPLAY1", true), (r"\\.\DISPLAY2", false)];
        assert!(extra_dock_displays(DockDisplays::Main, all).is_empty());
        assert_eq!(
            extra_dock_displays(DockDisplays::All, all),
            vec![r"\\.\DISPLAY2".to_owned()]
        );
        // One display: nothing extra either way.
        assert!(extra_dock_displays(DockDisplays::All, [(r"\\.\DISPLAY1", true)]).is_empty());
    }

    #[test]
    fn docks_follow_displays_coming_and_going() {
        let d = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let (start, stop) = reconcile_docks(&d(&["A", "B"]), &d(&["B", "C"]));
        assert_eq!(start, d(&["C"]));
        assert_eq!(stop, d(&["A"]));
        let (start, stop) = reconcile_docks(&d(&["B"]), &d(&["B"]));
        assert!(
            start.is_empty() && stop.is_empty(),
            "a Dock that stays is left alone"
        );
    }

    #[test]
    fn a_single_dock_shows_every_app() {
        assert!(!filters_by_display(
            DockDisplays::Main,
            DockAppsScope::ThisDisplay
        ));
        assert!(filters_by_display(
            DockDisplays::All,
            DockAppsScope::ThisDisplay
        ));
        assert!(!filters_by_display(
            DockDisplays::All,
            DockAppsScope::AllDisplays
        ));
    }
}
