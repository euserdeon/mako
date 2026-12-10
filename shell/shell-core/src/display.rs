//! Where the shell's bars sit on a monitor, given what Windows reserves there, and which
//! displays have a Dock.

use crate::i18n::SettingsStrings;
use serde::{Deserialize, Serialize};

use crate::window::{MonitorMetrics, ScreenRect};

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

/// The rectangle the Dock sits at the bottom of (its bottom edge is the Dock's floor).
///
/// - Replacing the taskbar, the Dock sits on the screen's own bottom edge: Explorer's taskbar
///   reserves nothing there (it hides automatically, see `taskbar.rs`).
/// - Otherwise it sits on the work area's bottom edge (above Explorer's taskbar), except that
///   the Dock's own reserved strip (`own_strip`, right below the work area) is part of its
///   floor: the Dock sits *in* the strip it reserved, not above it.
pub fn dock_anchor(
    monitor: MonitorMetrics,
    replace_taskbar: bool,
    own_strip: Option<ScreenRect>,
) -> ScreenRect {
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

/// Whether `strip` lies right below `work` (Windows put the work area's bottom edge on it).
fn strip_is_below(work: ScreenRect, strip: ScreenRect) -> bool {
    !strip.is_empty() && (strip.y - work.bottom()).abs() <= 1 && strip.bottom() > work.bottom()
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
