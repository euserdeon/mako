//! Settings → Desktop: the desktop Mako draws in place of Explorer's, with what the Finder keeps
//! in the desktop's View Options and in its own settings.

use shell_core::i18n::{DesktopStrings, SettingsStrings, desktop_strings_in, settings_strings};
use shell_core::{DesktopPreferences, DesktopSort, DesktopStackBy, Language};

use super::layout::{CardKind, Control, Popup, SliderId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DesktopSlider {
    IconSize,
    Grid,
    TextSize,
}

impl DesktopSlider {
    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::IconSize => t.desktop_icon_size,
            Self::Grid => t.desktop_grid,
            Self::TextSize => t.desktop_text_size,
        }
    }

    pub fn fraction(self, prefs: &DesktopPreferences) -> f32 {
        type P = DesktopPreferences;
        match self {
            Self::IconSize => {
                (prefs.icon_size - P::MIN_ICON_SIZE) / (P::MAX_ICON_SIZE - P::MIN_ICON_SIZE)
            }
            Self::Grid => prefs.grid_spacing,
            Self::TextSize => {
                (prefs.text_size - P::MIN_TEXT_SIZE) / (P::MAX_TEXT_SIZE - P::MIN_TEXT_SIZE)
            }
        }
    }

    pub fn set_fraction(self, prefs: &mut DesktopPreferences, fraction: f32) {
        type P = DesktopPreferences;
        let between = |low: f32, high: f32, step: f32| {
            ((low + fraction * (high - low)) / step).round() * step
        };
        match self {
            // Icons of every other size have edges between two pixels.
            Self::IconSize => {
                prefs.icon_size = between(P::MIN_ICON_SIZE, P::MAX_ICON_SIZE, 4.0);
            }
            Self::Grid => prefs.grid_spacing = (fraction * 100.0).round() / 100.0,
            Self::TextSize => {
                prefs.text_size = between(P::MIN_TEXT_SIZE, P::MAX_TEXT_SIZE, 1.0);
            }
        }
    }

    pub const fn captions(self, t: &SettingsStrings) -> (&'static str, &'static str) {
        match self {
            Self::Grid => (t.desktop_grid_tight, t.desktop_grid_wide),
            _ => (t.small, t.large),
        }
    }

    pub fn value_text(self, prefs: &DesktopPreferences) -> String {
        match self {
            Self::IconSize => format!("{0:.0} \u{d7} {0:.0}", prefs.icon_size),
            Self::Grid => format!("{:.0}%", prefs.grid_spacing * 100.0),
            Self::TextSize => format!("{:.0} pt", prefs.text_size),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DesktopPopup {
    StackBy,
    SortBy,
    Label,
}

/// The switches of the page, and the choices of its lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DesktopControl {
    Enabled,
    UseStacks,
    ItemInfo,
    IconPreview,
    HardDisks,
    ExternalDisks,
    OpticalDisks,
    Servers,
    ClickReveals,
    StackBy(DesktopStackBy),
    SortBy(DesktopSort),
    LabelRight(bool),
}

impl DesktopControl {
    /// A switch's state, `(on, dimmed)`.
    pub fn toggle_state(self, prefs: &DesktopPreferences) -> Option<(bool, bool)> {
        let on = match self {
            Self::Enabled => return Some((prefs.enabled, false)),
            Self::UseStacks => prefs.use_stacks,
            Self::ItemInfo => prefs.item_info,
            Self::IconPreview => prefs.icon_preview,
            Self::HardDisks => prefs.show_hard_disks,
            Self::ExternalDisks => prefs.show_external_disks,
            Self::OpticalDisks => prefs.show_optical_disks,
            Self::Servers => prefs.show_servers,
            Self::ClickReveals => prefs.click_reveals,
            Self::StackBy(_) | Self::SortBy(_) | Self::LabelRight(_) => return None,
        };
        // Explorer's desktop has none of these.
        Some((on, !prefs.enabled))
    }

    pub fn is_chosen(self, prefs: &DesktopPreferences) -> bool {
        match self {
            Self::StackBy(by) => prefs.stack_by == by,
            Self::SortBy(by) => prefs.sort_by == by,
            Self::LabelRight(right) => prefs.label_right == right,
            _ => false,
        }
    }

    pub fn activate(self, prefs: &mut DesktopPreferences) {
        let switch = match self {
            Self::Enabled => &mut prefs.enabled,
            Self::UseStacks => &mut prefs.use_stacks,
            Self::ItemInfo => &mut prefs.item_info,
            Self::IconPreview => &mut prefs.icon_preview,
            Self::HardDisks => &mut prefs.show_hard_disks,
            Self::ExternalDisks => &mut prefs.show_external_disks,
            Self::OpticalDisks => &mut prefs.show_optical_disks,
            Self::Servers => &mut prefs.show_servers,
            Self::ClickReveals => &mut prefs.click_reveals,
            Self::StackBy(by) => return prefs.stack_by = by,
            Self::SortBy(by) => return prefs.sort_by = by,
            Self::LabelRight(right) => return prefs.label_right = right,
        };
        *switch = !*switch;
    }
}

impl DesktopPopup {
    /// Whether what it sets applies right now.
    pub const fn matters(self, prefs: &DesktopPreferences) -> bool {
        prefs.enabled
            && match self {
                Self::StackBy => prefs.use_stacks,
                Self::SortBy => !prefs.use_stacks,
                Self::Label => true,
            }
    }
}

/// The desktop's own texts, in the language Settings is in.
fn texts(t: &SettingsStrings) -> &'static DesktopStrings {
    let language = Language::ALL
        .into_iter()
        .find(|&language| settings_strings(language).desktop_draw == t.desktop_draw);
    desktop_strings_in(language.unwrap_or_default())
}

/// A part of a page: its title and card, and the rows in it.
pub(super) struct Part {
    pub title: &'static str,
    pub card: CardKind,
    pub rows: Vec<Row>,
}

pub(super) enum Row {
    Switch(Control, &'static str, &'static str),
    List(Popup, &'static str, Vec<(Control, &'static str)>),
    Slider(SliderId),
    /// What it does, its label and hint, and what is on the button.
    Button(Control, &'static str, &'static str, &'static str),
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 4] {
    let d = texts(t);
    let list = |id, label, choices: Vec<(DesktopControl, &'static str)>| {
        let choices = choices
            .into_iter()
            .map(|(control, label)| (Control::Desktop(control), label))
            .collect();
        Row::List(Popup::Desktop(id), label, choices)
    };
    let slider = |id| Row::Slider(SliderId::Desktop(id));
    [
        Part {
            title: t.desktop,
            card: CardKind::Desktop,
            rows: vec![
                Row::Switch(
                    Control::Desktop(DesktopControl::Enabled),
                    t.desktop_draw,
                    t.desktop_draw_hint,
                ),
                Row::Switch(
                    Control::Desktop(DesktopControl::ClickReveals),
                    t.desktop_reveal,
                    t.desktop_reveal_hint,
                ),
            ],
        },
        Part {
            title: t.desktop_stacks,
            card: CardKind::DesktopStacks,
            rows: vec![
                Row::Switch(Control::Desktop(DesktopControl::UseStacks), d.use_stacks, ""),
                list(
                    DesktopPopup::StackBy,
                    d.group_stacks_by,
                    DesktopStackBy::ALL
                        .map(|by| (DesktopControl::StackBy(by), by.label(d)))
                        .to_vec(),
                ),
                list(
                    DesktopPopup::SortBy,
                    d.sort_by,
                    DesktopSort::ALL
                        .map(|by| (DesktopControl::SortBy(by), by.label(d)))
                        .to_vec(),
                ),
            ],
        },
        Part {
            title: t.desktop_view,
            card: CardKind::DesktopView,
            rows: vec![
                slider(DesktopSlider::IconSize),
                slider(DesktopSlider::Grid),
                slider(DesktopSlider::TextSize),
                list(
                    DesktopPopup::Label,
                    t.desktop_label,
                    vec![
                        (DesktopControl::LabelRight(false), t.desktop_label_bottom),
                        (DesktopControl::LabelRight(true), t.desktop_label_right),
                    ],
                ),
                Row::Switch(
                    Control::Desktop(DesktopControl::ItemInfo),
                    t.desktop_info,
                    t.desktop_info_hint,
                ),
                Row::Switch(
                    Control::Desktop(DesktopControl::IconPreview),
                    t.desktop_preview,
                    t.desktop_preview_hint,
                ),
            ],
        },
        Part {
            title: t.desktop_shown,
            card: CardKind::DesktopDisks,
            rows: vec![
                Row::Switch(Control::Desktop(DesktopControl::HardDisks), t.desktop_hard_disks, ""),
                Row::Switch(Control::Desktop(DesktopControl::ExternalDisks), t.desktop_external_disks, ""),
                Row::Switch(Control::Desktop(DesktopControl::OpticalDisks), t.desktop_optical_disks, ""),
                Row::Switch(Control::Desktop(DesktopControl::Servers), t.desktop_servers, ""),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_in_the_language_settings_is_in() {
        let parts = parts(settings_strings(Language::PtBr));
        let Row::Switch(_, label, _) = parts[1].rows[0] else {
            panic!("the stacks' switch");
        };
        assert_eq!(label, "Usar Conjuntos");
    }

    #[test]
    fn every_switch_flips_and_every_choice_is_kept() {
        let mut prefs = DesktopPreferences {
            enabled: true,
            ..DesktopPreferences::default()
        };
        for part in parts(settings_strings(Language::EnUs)) {
            for row in part.rows {
                match row {
                    Row::Switch(Control::Desktop(control), label, _) => {
                        let (before, _) = control.toggle_state(&prefs).expect(label);
                        control.activate(&mut prefs);
                        assert_eq!(control.toggle_state(&prefs).unwrap().0, !before, "{label}");
                        prefs.enabled = true;
                    }
                    Row::List(_, label, choices) => {
                        for (control, name) in choices {
                            let Control::Desktop(control) = control else {
                                panic!("{label}");
                            };
                            control.activate(&mut prefs);
                            assert!(control.is_chosen(&prefs), "{label}: {name}");
                        }
                    }
                    Row::Slider(SliderId::Desktop(slider)) => {
                        for fraction in [0.0, 0.5, 1.0] {
                            slider.set_fraction(&mut prefs, fraction);
                            assert_eq!(prefs, prefs.sanitize());
                            assert!((slider.fraction(&prefs) - fraction).abs() < 0.04);
                        }
                    }
                    _ => panic!("another page's row"),
                }
            }
        }
    }

    #[test]
    fn only_the_first_switch_works_while_explorer_draws_the_desktop() {
        let prefs = DesktopPreferences::default();
        assert_eq!(
            DesktopControl::Enabled.toggle_state(&prefs),
            Some((false, false))
        );
        assert_eq!(
            DesktopControl::UseStacks.toggle_state(&prefs),
            Some((false, true))
        );
        assert!(!DesktopPopup::SortBy.matters(&prefs));
    }
}
