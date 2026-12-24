//! Where what a page opens goes: in a tab, in front or behind, or in a window of its own.
//!
//! As in Safari's *Tabs* settings: *Open pages in tabs instead of windows* is about what pages open
//! by themselves, and the keys held with a click are the user's own say. Ctrl (or the middle
//! button) is a tab, Shift turns round whether it comes to the front, and Shift alone is a window.

use shell_core::ScreenRect;
use shell_core::sonari::settings::{PagesInTabs, SonariSettings};

use crate::app_window::WinModifiers;

/// What is known of a window a page asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    /// By a click, not by a script on its own.
    pub user: bool,
    /// By the middle button on a link.
    pub middle: bool,
    /// The page said how big its content is to be, in its own pixels.
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goes {
    Front,
    Behind,
    Window,
}

pub(super) fn goes(asked: Asked, mods: WinModifiers, set: &SonariSettings) -> Goes {
    if asked.user && (asked.middle || mods.ctrl && set.ctrl_click_opens_tab) {
        return if set.new_tab_comes_forward == mods.shift { Goes::Behind } else { Goes::Front };
    }
    let own = match set.pages_in_tabs {
        PagesInTabs::Never => true,
        PagesInTabs::Automatically => asked.size.is_some(),
        PagesInTabs::Always => false,
    };
    if own || asked.user && mods.shift && !mods.ctrl { Goes::Window } else { Goes::Front }
}

/// Where a window for content of `size` goes, with `bar` DIPs of toolbar over it: over the middle of
/// `opener`, as big as was asked for but whole inside `area`, and never less than `least` pixels.
pub(super) fn place(size: (u32, u32), bar: f32, opener: ScreenRect, area: ScreenRect, least: (i32, i32), scale: f32) -> ScreenRect {
    // A page may ask for any number.
    let px = |dips: u32, more: f32| ((dips.min(20_000) as f32 + more) * scale).round() as i32;
    let width = px(size.0, 0.0).max(least.0).min(area.width);
    let height = px(size.1, bar).max(least.1).min(area.height);
    let within = |middle: i32, size: i32, from: i32, room: i32| (middle - size / 2).clamp(from, from + room - size);
    ScreenRect::new(
        within(opener.x + opener.width / 2, width, area.x, area.width),
        within(opener.y + opener.height / 2, height, area.y, area.height),
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(ctrl: bool, shift: bool) -> WinModifiers {
        WinModifiers { ctrl, shift, ..Default::default() }
    }

    #[test]
    fn a_click_with_ctrl_is_a_tab_and_shift_turns_round_where() {
        let click = Asked { user: true, ..Asked::default() };
        let wheel = Asked { middle: true, ..click };
        let set = |forward| SonariSettings { new_tab_comes_forward: forward, ..SonariSettings::default() };
        for (asked, mods) in [(click, held(true, false)), (wheel, held(false, false))] {
            assert_eq!(goes(asked, mods, &set(false)), Goes::Behind);
            assert_eq!(goes(asked, mods, &set(true)), Goes::Front);
            let shift = WinModifiers { shift: true, ..mods };
            assert_eq!(goes(asked, shift, &set(false)), Goes::Front);
            assert_eq!(goes(asked, shift, &set(true)), Goes::Behind);
        }
        assert_eq!(goes(click, held(false, true), &set(false)), Goes::Window);
        // A script that opens something while Shift happens to be held says nothing of a window.
        assert_eq!(goes(Asked::default(), held(false, true), &set(false)), Goes::Front);
        let off = SonariSettings { ctrl_click_opens_tab: false, ..set(false) };
        assert_eq!(goes(click, held(true, false), &off), Goes::Front);
    }

    #[test]
    fn what_a_page_opens_by_itself_goes_where_the_settings_say() {
        let plain = Asked { user: true, ..Asked::default() };
        let sized = Asked { size: Some((500, 600)), ..plain };
        let of = |asked, pages_in_tabs| goes(asked, held(false, false), &SonariSettings { pages_in_tabs, ..SonariSettings::default() });
        assert_eq!([of(plain, PagesInTabs::Never), of(sized, PagesInTabs::Never)], [Goes::Window; 2]);
        assert_eq!([of(plain, PagesInTabs::Automatically), of(sized, PagesInTabs::Automatically)], [Goes::Front, Goes::Window]);
        assert_eq!([of(plain, PagesInTabs::Always), of(sized, PagesInTabs::Always)], [Goes::Front; 2]);
        // Ctrl is a tab whatever they say.
        let never = SonariSettings { pages_in_tabs: PagesInTabs::Never, ..SonariSettings::default() };
        assert_eq!(goes(sized, held(true, false), &never), Goes::Behind);
    }

    #[test]
    fn a_window_of_a_page_is_whole_on_the_screen() {
        let area = ScreenRect::new(-1366, 0, 1366, 728);
        let opener = ScreenRect::new(-1300, 100, 1000, 600);
        let at = place((800, 500), 52.0, opener, area, (560, 380), 1.0);
        assert_eq!((at.width, at.height), (800, 552));
        assert_eq!((at.x, at.y), (-1200, 124), "over the middle of the one that asked");
        let small = place((10, 10), 52.0, opener, area, (560, 380), 1.0);
        assert_eq!((small.width, small.height), (560, 380));
        for scale in [1.0, 1.5, 2.0] {
            let huge = place((u32::MAX, u32::MAX), 52.0, opener, area, (560, 380), scale);
            assert_eq!(huge, area);
        }
    }
}
