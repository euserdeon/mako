//! Settings → Desktop & Dock → New windows: where an app's new window opens. The switches of one
//! app at a time are in the Windows card above it, laid out with the page.

use shell_core::i18n::SettingsStrings;
use shell_core::{NewWindowSize, WindowPreferences};

use super::desktop_page::{Part, Row};
use super::layout::{CardKind, Control, Popup, SliderId};

/// The lists of the section.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WindowsPopup {
    Size,
}

/// The sliders of the section.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WindowsSlider {
    /// How much of the display Mako's size takes.
    SizePercent,
}

impl WindowsSlider {
    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::SizePercent => t.windows_size_percent,
        }
    }

    /// It sets Mako's size, which is also the largest a window that keeps the app's size gets:
    /// it counts whenever new windows are centered.
    pub const fn matters(self, prefs: &WindowPreferences) -> bool {
        prefs.center_new
    }

    pub fn fraction(self, prefs: &WindowPreferences) -> f32 {
        type P = WindowPreferences;
        f32::from(prefs.size_percent.saturating_sub(P::MIN_SIZE_PERCENT))
            / f32::from(P::MAX_SIZE_PERCENT - P::MIN_SIZE_PERCENT)
    }

    /// Whole percents, as the knob steps.
    pub fn set_fraction(self, prefs: &mut WindowPreferences, fraction: f32) {
        type P = WindowPreferences;
        let span = f32::from(P::MAX_SIZE_PERCENT - P::MIN_SIZE_PERCENT);
        prefs.size_percent = P::MIN_SIZE_PERCENT + (fraction.clamp(0.0, 1.0) * span).round() as u8;
    }

    pub const fn captions(self, t: &SettingsStrings) -> (&'static str, &'static str) {
        (t.small, t.large)
    }

    pub fn value_text(self, prefs: &WindowPreferences) -> String {
        format!("{}%", prefs.size_percent)
    }
}

/// The switches of the section and the choices of its list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WindowsControl {
    CenterNew,
    Size(NewWindowSize),
    CenterMaximized,
    OneApp,
    OneAppDockOnly,
}

impl WindowsControl {
    /// A switch's state, `(on, dimmed)`: the ones under a switch recede while it is off.
    pub const fn toggle_state(self, prefs: &WindowPreferences) -> Option<(bool, bool)> {
        match self {
            Self::CenterNew => Some((prefs.center_new, false)),
            Self::CenterMaximized => Some((prefs.center_maximized, !prefs.center_new)),
            Self::OneApp => Some((prefs.one_app, false)),
            Self::OneAppDockOnly => Some((prefs.one_app_dock_only, !prefs.one_app)),
            Self::Size(_) => None,
        }
    }

    pub fn is_chosen(self, prefs: &WindowPreferences) -> bool {
        matches!(self, Self::Size(size) if prefs.new_size == size)
    }

    pub const fn activate(self, prefs: &mut WindowPreferences) {
        match self {
            Self::CenterNew => prefs.center_new = !prefs.center_new,
            Self::Size(size) => prefs.new_size = size,
            Self::CenterMaximized => prefs.center_maximized = !prefs.center_maximized,
            Self::OneApp => prefs.one_app = !prefs.one_app,
            Self::OneAppDockOnly => prefs.one_app_dock_only = !prefs.one_app_dock_only,
        }
    }
}

pub(super) const fn size_label(size: NewWindowSize, t: &SettingsStrings) -> &'static str {
    match size {
        NewWindowSize::App => t.windows_size_app,
        NewWindowSize::Mako => t.windows_size_mako,
    }
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 1] {
    let switch = |control, label, hint| Row::Switch(Control::Windows(control), label, hint);
    let sizes = NewWindowSize::ALL
        .iter()
        .map(|size| (Control::Windows(WindowsControl::Size(*size)), size_label(*size, t)))
        .collect();
    [Part {
        title: t.windows_new_section,
        card: CardKind::NewWindows,
        rows: vec![
            switch(WindowsControl::CenterNew, t.windows_center_new, t.windows_center_new_hint),
            Row::List(Popup::Windows(WindowsPopup::Size), t.windows_size, sizes),
            Row::Slider(SliderId::Windows(WindowsSlider::SizePercent)),
            switch(
                WindowsControl::CenterMaximized,
                t.windows_center_maximized,
                t.windows_center_maximized_hint,
            ),
        ],
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::settings_strings;

    #[test]
    fn every_switch_flips_and_every_choice_is_kept() {
        for language in [Language::EnUs, Language::PtBr] {
            let mut prefs = WindowPreferences::default();
            for part in parts(settings_strings(language)) {
                assert!(!part.title.is_empty());
                for row in part.rows {
                    match row {
                        Row::Switch(Control::Windows(control), label, hint) => {
                            assert!(!label.is_empty() && !hint.is_empty());
                            let (before, _) = control.toggle_state(&prefs).expect(label);
                            control.activate(&mut prefs);
                            assert_eq!(control.toggle_state(&prefs).unwrap().0, !before, "{label}");
                            control.activate(&mut prefs);
                        }
                        Row::List(_, label, choices) => {
                            assert_eq!(choices.len(), NewWindowSize::ALL.len());
                            for (control, name) in choices {
                                let Control::Windows(control) = control else {
                                    panic!("{label}");
                                };
                                assert!(!name.is_empty());
                                control.activate(&mut prefs);
                                assert!(control.is_chosen(&prefs), "{label}: {name}");
                            }
                        }
                        Row::Slider(SliderId::Windows(slider)) => {
                            assert!(!slider.label(settings_strings(language)).is_empty());
                        }
                        _ => panic!("another page's row"),
                    }
                }
            }
        }
    }

    #[test]
    fn off_by_default_and_the_options_under_a_switch_recede_while_it_is_off() {
        let mut prefs = WindowPreferences::default();
        assert_eq!(WindowsControl::CenterNew.toggle_state(&prefs), Some((false, false)));
        assert_eq!(WindowsControl::OneApp.toggle_state(&prefs), Some((false, false)));
        assert_eq!(WindowsControl::CenterMaximized.toggle_state(&prefs), Some((false, true)));
        assert_eq!(WindowsControl::OneAppDockOnly.toggle_state(&prefs), Some((false, true)));
        assert!(WindowsControl::Size(NewWindowSize::App).is_chosen(&prefs));
        let slider = WindowsSlider::SizePercent;
        assert!(!slider.matters(&prefs));
        WindowsControl::CenterNew.activate(&mut prefs);
        WindowsControl::OneApp.activate(&mut prefs);
        assert_eq!(WindowsControl::CenterMaximized.toggle_state(&prefs), Some((false, false)));
        assert_eq!(WindowsControl::OneAppDockOnly.toggle_state(&prefs), Some((false, false)));
        assert!(slider.matters(&prefs), "the largest a window that keeps its size gets");
        WindowsControl::Size(NewWindowSize::Mako).activate(&mut prefs);
        assert!(slider.matters(&prefs));
    }

    #[test]
    fn the_slider_steps_in_whole_percents_across_the_whole_range() {
        let slider = WindowsSlider::SizePercent;
        let mut prefs = WindowPreferences::default();
        assert_eq!(slider.value_text(&prefs), "72%");
        slider.set_fraction(&mut prefs, 0.0);
        assert_eq!(prefs.size_percent, WindowPreferences::MIN_SIZE_PERCENT);
        slider.set_fraction(&mut prefs, 1.0);
        assert_eq!(prefs.size_percent, WindowPreferences::MAX_SIZE_PERCENT);
        assert!((slider.fraction(&prefs) - 1.0).abs() < f32::EPSILON);
        for percent in WindowPreferences::MIN_SIZE_PERCENT..=WindowPreferences::MAX_SIZE_PERCENT {
            prefs.size_percent = percent;
            let fraction = slider.fraction(&prefs);
            slider.set_fraction(&mut prefs, fraction);
            assert_eq!(prefs.size_percent, percent, "round trip");
        }
    }
}
