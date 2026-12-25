//! What tells the window's profile from the others, the same wherever it is told: its symbol, its
//! name and its colour, in the toolbar's capsule and its menu, on the sidebar, in the window's
//! title and on its Start Page, as Safari 27 has them, where they were measured.
//!
//! With one profile none of it shows: Sonari looks as it did before there were any.

use mako_ui::color::with_alpha;
use mako_ui::tokens::ThemeTokens as Palette;
use shell_core::ScreenRect;
use shell_core::i18n::fill;
use shell_core::sonari::profiles::{FIRST, Profile, Symbol, Tint};
use shell_ui::GlassMenuIcon;

use super::menus::{Action, Builder};
use super::prefs_lists::profile_name;
use super::scene::mix;
use super::together::{Opening, Order};
use super::{SonariApp, Surface};
use crate::app_window::MakoAppWindow;

/// What the profile of a window looks like in its toolbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Face {
    pub symbol: Symbol,
    pub tint: Tint,
    /// It is the one that was always there, which with no colour of its own is plain glass.
    pub first: bool,
    /// Its Start Page is in front, whose colour goes on up into the toolbar.
    pub over_page: bool,
}

impl Face {
    /// What its capsule is full of, in a window in `front` or behind; none when it is of glass.
    pub(super) fn capsule(self, palette: &Palette, front: bool) -> Option<u32> {
        // The same over a site and over its own page: a little lighter than the colour itself.
        let own = self.tint.over_itself().map(|(_, capsule)| capsule).or((!self.first).then_some(palette.blue))?;
        Some(match (front, self.over_itself()) {
            (true, _) => own,
            (false, Some(_)) => 0x24_000000,
            (false, None) if palette.dark => super::night::dusk(0xFF_474747),
            (false, None) => 0xFF_D9D9D9,
        })
    }

    /// The ink on that.
    pub(super) fn ink(self, dark: bool, front: bool) -> u32 {
        match (front, self.over_itself()) {
            (true, _) => 0xFF_FFFFFF,
            (false, Some(_)) => 0x99_FFFFFF,
            (false, None) if dark => 0xFF_878787,
            (false, None) => 0xFF_E6E6E6,
        }
    }

    /// What the toolbar's other capsules are full of over the profile's own page.
    pub(super) fn shell(self) -> Option<u32> {
        self.over_itself().map(|(glass, _)| glass)
    }

    fn over_itself(self) -> Option<(u32, u32)> {
        self.tint.over_itself().filter(|_| self.over_page)
    }
}

/// `argb` nearer to white by `much`, as far seen through as it was.
pub(super) fn lighter(argb: u32, much: f32) -> u32 {
    argb & 0xFF00_0000 | mix(argb, 0xFF_FFFFFF, much) & 0xFF_FFFF
}

/// The colour of a profile's Start Page. One with none has a grey, which follows the theme.
pub(super) fn page_colour(tint: Tint, dark: bool) -> u32 {
    tint.argb().unwrap_or(if dark { super::night::dusk(0xFF_2B2B2D) } else { 0xFF_DBDBDB })
}

/// The sidebar's glass over a page of `tint`: that colour, much darker or much lighter.
pub(super) fn side_colour(tint: Tint, dark: bool) -> Option<u32> {
    let argb = tint.argb()?;
    Some(with_alpha(if dark { mix(argb, 0xFF_000000, 0.45) } else { mix(argb, 0xFF_FFFFFF, 0.66) }, 0.94))
}

impl SonariApp {
    /// The colour and the symbol behind the Start Page in front, when the profile's are there: that
    /// page has nothing of its own behind it, and there are profiles to tell apart.
    pub(super) fn profile_page(&self) -> Option<(Tint, Symbol)> {
        let look = self.profile_shown_on_bar()?.start_look()?;
        self.board().is_none_or(|page| page.background.is_none()).then_some(look)
    }

    /// The colour of the profile's Start Page, while that is what the window shows.
    fn page_tint(&self) -> Option<Tint> {
        (self.surface() == Surface::Start && !self.overview).then(|| self.profile_page())?.map(|(tint, _)| tint)
    }

    /// The colour the toolbar takes from the profile's Start Page under it, and whether what is on
    /// it is white. In the dark only a deep colour goes up into it.
    pub(super) fn page_tone(&self, dark: bool) -> Option<(u32, bool)> {
        let tint = self.page_tint()?;
        let deep = if tint == Tint::None { dark } else { tint.is_deep() };
        (!dark || deep).then(|| (page_colour(tint, dark), deep))
    }

    /// What the sidebar is over then.
    pub(super) fn side_tone(&self, dark: bool) -> Option<u32> {
        side_colour(self.page_tint()?, dark)
    }

    pub(super) fn face(&self, dark: bool) -> Option<Face> {
        let over_page = self.page_tone(dark).is_some();
        self.profile_shown_on_bar().map(|profile| Face { symbol: profile.symbol, tint: profile.tint, first: profile.id == FIRST, over_page })
    }

    /// What the window's profile is called, when there are several.
    pub(super) fn profile_told(&self) -> Option<String> {
        self.profile_shown_on_bar().map(|profile| profile_name(profile, self.strings()).to_string())
    }

    /// Before the window's own tabs in the menu of the capsule: the profiles this window can turn to,
    /// while it has nothing but a Start Page, and whose the tabs are.
    pub(super) fn profile_head(&self, b: &mut Builder) {
        let Some(own) = self.profile_shown_on_bar() else {
            return;
        };
        let t = self.strings();
        if self.is_untouched() {
            for profile in self.prefs.settings.profiles.all().filter(|profile| profile.id != own.id) {
                b.item(&fill(t.menu_profile_switch, &[&profile_name(profile, t)]), icon(profile), None, Action::SwitchProfile(profile.id.clone()));
            }
            b.separator();
        }
        b.section(profile_name(own, t));
    }

    /// This window gives its place to one of `profile`, as large and right where it is.
    pub(super) fn switch_profile(&mut self, window: &mut MakoAppWindow, profile: String) {
        if !self.is_untouched() || profile == self.profile || self.prefs.settings.profiles.get(&profile).is_none() {
            return;
        }
        let now = self.as_it_is(window);
        let place = now.rect.map(|(x, y, width, height)| ScreenRect { x, y, width, height });
        self.shared.order(Order::Open(Opening { profile, place, maximized: now.maximized, ..Default::default() }));
        self.leaves_anyway = true;
        self.leave(window);
    }
}

/// The symbol of `profile` on a menu's row.
pub(super) fn icon(profile: &Profile) -> GlassMenuIcon {
    GlassMenuIcon::Profile(profile.symbol)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(tint: Tint, first: bool, over_page: bool) -> Face {
        Face { symbol: Symbol::Badge, tint, first, over_page }
    }

    #[test]
    fn a_capsule_is_of_the_profiles_colour_and_of_glass_only_for_the_first() {
        for dark in [false, true] {
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            assert_eq!(face(Tint::Pink, false, false).capsule(&palette, true), Some(0xFF_E78BA8));
            assert_eq!(face(Tint::Pink, true, false).capsule(&palette, true), Some(0xFF_E78BA8));
            assert_eq!(face(Tint::None, false, false).capsule(&palette, true), Some(palette.blue), "another with no colour has the accent");
            for front in [false, true] {
                assert_eq!(face(Tint::None, true, false).capsule(&palette, front), None);
            }
            // Behind, all of them are grey.
            let behind = face(Tint::Pink, false, false).capsule(&palette, false);
            assert_eq!(behind, face(Tint::Green, false, false).capsule(&palette, false));
            assert_eq!(behind, Some(if dark { 0xFF_474747 } else { 0xFF_D9D9D9 }));
        }
    }

    #[test]
    fn over_its_own_page_the_capsules_stand_out() {
        let palette = Palette::from_appearance(&shell_core::Appearance::default(), true);
        for tint in Tint::ALL.into_iter().filter(|tint| *tint != Tint::None) {
            let face = face(tint, false, true);
            assert_ne!(face.shell(), Some(page_colour(tint, true)), "{tint:?}");
            assert_ne!(face.capsule(&palette, true), tint.argb(), "{tint:?}");
            assert_eq!(Face { over_page: false, ..face }.shell(), None);
        }
        assert_eq!(face(Tint::None, false, true).shell(), None, "a grey page has the usual glass");
    }

    #[test]
    fn what_is_seen_through_stays_so_when_lit() {
        assert_eq!(lighter(0xFF_ED709E, 0.0), 0xFF_ED709E);
        assert_eq!(lighter(0xFF_ED709E, 0.1), 0xFF_EF7EA8);
        assert_eq!(lighter(0x24_000000, 0.2) >> 24, 0x24);
    }
}
