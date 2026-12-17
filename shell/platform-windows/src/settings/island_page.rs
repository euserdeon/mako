//! Settings → Island: what it is made of, when it is there and what it shows.

use shell_core::i18n::SettingsStrings;
use shell_core::{
    IslandDisplay, IslandIdle, IslandLook, IslandModule, IslandOpening, IslandPreferences,
    IslandShape, MenuBarHideMode,
};

use super::desktop_page::{Part, Row};
use super::layout::{CardKind, Control, Popup, SliderId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum IslandSlider {
    Size,
    Corners,
    Bounce,
    LyricsSooner,
}

impl IslandSlider {
    const fn range(self) -> (u8, u8) {
        match self {
            Self::Size => IslandPreferences::SIZES,
            Self::Corners => IslandPreferences::CORNERS,
            Self::Bounce => (0, 100),
            Self::LyricsSooner => IslandPreferences::SOONER,
        }
    }

    const fn value(self, prefs: &IslandPreferences) -> u8 {
        match self {
            Self::Size => prefs.size,
            Self::Corners => prefs.corners,
            Self::Bounce => prefs.bounce,
            Self::LyricsSooner => prefs.lyrics_sooner,
        }
    }

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Size => t.size,
            Self::Corners => t.island_corners,
            Self::Bounce => t.island_bounce,
            Self::LyricsSooner => t.island_lyrics_timing,
        }
    }

    pub fn fraction(self, prefs: &IslandPreferences) -> f32 {
        let (low, high) = self.range();
        (f32::from(self.value(prefs)) - f32::from(low)) / f32::from(high - low)
    }

    pub fn set_fraction(self, prefs: &mut IslandPreferences, fraction: f32) {
        let (low, high) = self.range();
        let value = low + (fraction.clamp(0.0, 1.0) * f32::from(high - low)).round() as u8;
        match self {
            Self::Size => prefs.size = value,
            Self::Corners => prefs.corners = value,
            Self::Bounce => prefs.bounce = value,
            Self::LyricsSooner => prefs.lyrics_sooner = value,
        }
    }

    pub const fn captions(self, t: &SettingsStrings) -> (&'static str, &'static str) {
        match self {
            Self::Size => (t.small, t.large),
            Self::Corners => (t.island_square, t.island_round),
            Self::Bounce => (t.island_firm, t.island_bouncy),
            Self::LyricsSooner => (t.island_lyrics_later, t.island_lyrics_sooner),
        }
    }

    pub fn value_text(self, prefs: &IslandPreferences) -> String {
        match self {
            Self::LyricsSooner => format!("{:+.1} s", prefs.lyrics_shift()),
            _ => format!("{}%", self.value(prefs)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum IslandPopup {
    Look,
    Shape,
    Idle,
    Hide,
    Display,
    Opening,
}

/// The switches of the page, the choices of its lists and its button.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum IslandControl {
    Enabled,
    Shows(IslandModule),
    CoverColor,
    OverFullScreen,
    Lyrics,
    LyricsSmall,
    Look(IslandLook),
    Shape(IslandShape),
    Idle(IslandIdle),
    Hide(MenuBarHideMode),
    Display(IslandDisplay),
    Opening(IslandOpening),
    /// Opens Windows' own page, where the user lets apps read notifications.
    AllowNotices,
}

impl IslandControl {
    /// A switch's state, `(on, dimmed)`.
    pub const fn toggle_state(self, prefs: &IslandPreferences) -> Option<(bool, bool)> {
        let (on, matters) = match self {
            Self::Enabled => return Some((prefs.enabled, false)),
            Self::Shows(module) => (prefs.module(module), true),
            Self::CoverColor => (prefs.cover_color, prefs.music),
            Self::OverFullScreen => (prefs.over_full_screen, prefs.levels),
            Self::Lyrics => (prefs.lyrics, prefs.music),
            Self::LyricsSmall => (prefs.lyrics_small, prefs.music && prefs.lyrics),
            _ => return None,
        };
        Some((on, !prefs.enabled || !matters))
    }

    pub fn is_chosen(self, prefs: &IslandPreferences) -> bool {
        match self {
            Self::Look(look) => prefs.look == look,
            Self::Shape(shape) => prefs.shape == shape,
            Self::Idle(idle) => prefs.idle == idle,
            Self::Hide(hide) => prefs.hide == hide,
            Self::Display(display) => prefs.display == display,
            Self::Opening(opening) => prefs.opening == opening,
            _ => false,
        }
    }

    pub const fn activate(self, prefs: &mut IslandPreferences) {
        match self {
            Self::Enabled => prefs.enabled = !prefs.enabled,
            Self::Shows(module) => prefs.toggle(module),
            Self::CoverColor => prefs.cover_color = !prefs.cover_color,
            Self::OverFullScreen => prefs.over_full_screen = !prefs.over_full_screen,
            Self::Lyrics => prefs.lyrics = !prefs.lyrics,
            Self::LyricsSmall => prefs.lyrics_small = !prefs.lyrics_small,
            Self::Look(look) => prefs.look = look,
            Self::Shape(shape) => prefs.shape = shape,
            Self::Idle(idle) => prefs.idle = idle,
            Self::Hide(hide) => prefs.hide = hide,
            Self::Display(display) => prefs.display = display,
            Self::Opening(opening) => prefs.opening = opening,
            Self::AllowNotices => {}
        }
    }
}

const fn module_text(
    module: IslandModule,
    t: &SettingsStrings,
) -> (&'static str, &'static str) {
    match module {
        IslandModule::Music => (t.island_music, t.island_music_hint),
        IslandModule::Notices => (t.island_notices, t.island_notices_hint),
        IslandModule::Levels => (t.island_levels, t.island_levels_hint),
        IslandModule::Timers => (t.island_timers, t.island_timers_hint),
        IslandModule::Clipboard => (t.island_clipboard, t.island_clipboard_hint),
        IslandModule::Files => (t.island_files, t.island_files_hint),
        IslandModule::System => (t.island_system, t.island_system_hint),
    }
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 5] {
    let switch = |control, label, hint| Row::Switch(Control::Island(control), label, hint);
    let list = |id, label, choices: &[(IslandControl, &'static str)]| {
        let choices =
            choices.iter().map(|(control, label)| (Control::Island(*control), *label)).collect();
        Row::List(Popup::Island(id), label, choices)
    };
    let slider = |id| Row::Slider(SliderId::Island(id));
    let shows = IslandModule::ALL.map(|module| {
        let (label, hint) = module_text(module, t);
        switch(IslandControl::Shows(module), label, hint)
    });
    [
        Part {
            title: t.island,
            card: CardKind::Island,
            rows: vec![
                switch(IslandControl::Enabled, t.island_show, t.island_show_hint),
                list(
                    IslandPopup::Idle,
                    t.island_idle,
                    &[
                        (IslandControl::Idle(IslandIdle::Hidden), t.island_idle_hidden),
                        (IslandControl::Idle(IslandIdle::Small), t.island_idle_small),
                        (IslandControl::Idle(IslandIdle::Clock), t.island_idle_clock),
                        (IslandControl::Idle(IslandIdle::System), t.island_idle_system),
                    ],
                ),
                list(
                    IslandPopup::Hide,
                    t.island_hide,
                    &[
                        (IslandControl::Hide(MenuBarHideMode::Always), t.always),
                        (IslandControl::Hide(MenuBarHideMode::WithWindow), t.menu_bar_with_window),
                        (IslandControl::Hide(MenuBarHideMode::FullScreen), t.in_full_screen),
                        (IslandControl::Hide(MenuBarHideMode::Never), t.never),
                    ],
                ),
                list(
                    IslandPopup::Opening,
                    t.island_opening,
                    &[
                        (IslandControl::Opening(IslandOpening::Click), t.island_opening_click),
                        (IslandControl::Opening(IslandOpening::Hover), t.island_opening_hover),
                    ],
                ),
                list(
                    IslandPopup::Display,
                    t.island_display,
                    &[
                        (IslandControl::Display(IslandDisplay::Main), t.island_display_main),
                        (IslandControl::Display(IslandDisplay::Pointer), t.island_display_pointer),
                    ],
                ),
            ],
        },
        Part {
            title: t.island_look,
            card: CardKind::IslandLook,
            rows: vec![
                list(
                    IslandPopup::Look,
                    t.island_material,
                    &[
                        (IslandControl::Look(IslandLook::Black), t.island_black),
                        (IslandControl::Look(IslandLook::Glass), t.liquid_glass),
                    ],
                ),
                list(
                    IslandPopup::Shape,
                    t.island_shape,
                    &[
                        (IslandControl::Shape(IslandShape::Notch), t.island_notch),
                        (IslandControl::Shape(IslandShape::Pill), t.island_pill),
                    ],
                ),
                slider(IslandSlider::Size),
                slider(IslandSlider::Corners),
                slider(IslandSlider::Bounce),
                switch(IslandControl::CoverColor, t.island_cover_color, t.island_cover_color_hint),
            ],
        },
        Part { title: t.island_shows, card: CardKind::IslandShows, rows: shows.into() },
        Part {
            title: t.island_lyrics,
            card: CardKind::IslandLyrics,
            rows: vec![
                switch(IslandControl::Lyrics, t.island_lyrics, t.island_lyrics_about),
                switch(
                    IslandControl::LyricsSmall,
                    t.island_lyrics_small,
                    t.island_lyrics_small_hint,
                ),
                slider(IslandSlider::LyricsSooner),
            ],
        },
        Part {
            title: t.island_more,
            card: CardKind::IslandMore,
            rows: vec![
                switch(
                    IslandControl::OverFullScreen,
                    t.island_over_full_screen,
                    t.island_over_full_screen_hint,
                ),
                Row::Button(
                    Control::Island(IslandControl::AllowNotices),
                    t.island_allow,
                    t.island_allow_hint,
                    t.island_allow_button,
                ),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::settings_strings;

    #[test]
    fn every_switch_flips_every_choice_is_kept_and_every_slider_goes_all_the_way() {
        let mut prefs = IslandPreferences { enabled: true, ..Default::default() };
        for part in parts(settings_strings(Language::EnUs)) {
            for row in part.rows {
                match row {
                    Row::Switch(Control::Island(control), label, _) => {
                        let (before, _) = control.toggle_state(&prefs).expect(label);
                        control.activate(&mut prefs);
                        assert_eq!(control.toggle_state(&prefs).unwrap().0, !before, "{label}");
                        control.activate(&mut prefs);
                    }
                    Row::List(_, label, choices) => {
                        for (control, name) in choices {
                            let Control::Island(control) = control else {
                                panic!("{label}");
                            };
                            control.activate(&mut prefs);
                            assert!(control.is_chosen(&prefs), "{label}: {name}");
                        }
                    }
                    Row::Slider(SliderId::Island(slider)) => {
                        for fraction in [0.0, 0.5, 1.0] {
                            slider.set_fraction(&mut prefs, fraction);
                            assert_eq!(prefs, prefs.sanitize());
                            assert!((slider.fraction(&prefs) - fraction).abs() < 0.02);
                        }
                    }
                    Row::Button(Control::Island(IslandControl::AllowNotices), ..) => {}
                    _ => panic!("another page's row"),
                }
            }
        }
    }

    #[test]
    fn with_the_island_off_only_its_own_switch_works() {
        let off = IslandPreferences::default();
        assert_eq!(IslandControl::Enabled.toggle_state(&off), Some((false, false)));
        let shows = IslandControl::Shows(IslandModule::Music);
        assert_eq!(shows.toggle_state(&off), Some((true, true)));
    }
}
