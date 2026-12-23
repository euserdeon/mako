//! Settings → Desktop & Dock → Mission Control and Hot Corners, as macOS has them there.

use shell_core::i18n::SettingsStrings;
use shell_core::{HotCornerAction, MissionControlKeys, MissionControlPreferences, ScreenCorner};

use super::desktop_page::{Part, Row};
use super::layout::{CardKind, Control, Popup};

/// The lists of the section: the keys, and what each corner does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MissionPopup {
    Keys,
    Corner(ScreenCorner),
}

/// The switches of the section and the choices of its lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MissionControl {
    GroupByApp,
    WinTab,
    Keys(MissionControlKeys),
    Corner(ScreenCorner, HotCornerAction),
}

impl MissionControl {
    /// A switch's state, `(on, dimmed)`.
    pub const fn toggle_state(self, prefs: &MissionControlPreferences) -> Option<(bool, bool)> {
        match self {
            Self::GroupByApp => Some((prefs.group_by_app, false)),
            Self::WinTab => Some((prefs.win_tab, false)),
            _ => None,
        }
    }

    pub fn is_chosen(self, prefs: &MissionControlPreferences) -> bool {
        match self {
            Self::Keys(keys) => prefs.keys == keys,
            Self::Corner(corner, action) => prefs.hot_corners.get(corner) == action,
            _ => false,
        }
    }

    pub const fn activate(self, prefs: &mut MissionControlPreferences) {
        match self {
            Self::GroupByApp => prefs.group_by_app = !prefs.group_by_app,
            Self::WinTab => prefs.win_tab = !prefs.win_tab,
            Self::Keys(keys) => prefs.keys = keys,
            Self::Corner(corner, action) => prefs.hot_corners.set(corner, action),
        }
    }
}

pub(super) const fn corner_label(corner: ScreenCorner, t: &SettingsStrings) -> &'static str {
    match corner {
        ScreenCorner::TopLeft => t.hot_corner_top_left,
        ScreenCorner::TopRight => t.hot_corner_top_right,
        ScreenCorner::BottomLeft => t.hot_corner_bottom_left,
        ScreenCorner::BottomRight => t.hot_corner_bottom_right,
    }
}

pub(super) const fn action_label(action: HotCornerAction, t: &SettingsStrings) -> &'static str {
    match action {
        HotCornerAction::Nothing => t.hot_corner_nothing,
        HotCornerAction::MissionControl => t.mission_control,
        HotCornerAction::AppWindows => t.hot_corner_app_windows,
        HotCornerAction::Desktop => t.hot_corner_desktop,
        HotCornerAction::NotificationCenter => t.hot_corner_notification_center,
        HotCornerAction::Launcher => t.hot_corner_launcher,
        HotCornerAction::LockScreen => t.hot_corner_lock_screen,
    }
}

pub(super) const fn keys_label(keys: MissionControlKeys, t: &SettingsStrings) -> &'static str {
    match keys {
        MissionControlKeys::CtrlArrows => t.mission_control_keys_ctrl,
        MissionControlKeys::CtrlWinArrows => t.mission_control_keys_ctrl_win,
        MissionControlKeys::FunctionKey => t.mission_control_keys_f3,
        MissionControlKeys::Off => t.mission_control_keys_none,
    }
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 2] {
    let switch = |control, label, hint| Row::Switch(Control::Mission(control), label, hint);
    let keys = MissionControlKeys::ALL
        .iter()
        .map(|keys| (Control::Mission(MissionControl::Keys(*keys)), keys_label(*keys, t)))
        .collect();
    let corners = ScreenCorner::ALL.map(|corner| {
        let choices = HotCornerAction::ALL
            .iter()
            .map(|action| {
                (Control::Mission(MissionControl::Corner(corner, *action)), action_label(*action, t))
            })
            .collect();
        Row::List(Popup::Mission(MissionPopup::Corner(corner)), corner_label(corner, t), choices)
    });
    [
        Part {
            title: t.mission_control,
            card: CardKind::MissionControl,
            rows: vec![
                switch(MissionControl::GroupByApp, t.mission_control_group, t.mission_control_group_hint),
                Row::List(Popup::Mission(MissionPopup::Keys), t.mission_control_keys, keys),
                switch(MissionControl::WinTab, t.mission_control_win_tab, t.mission_control_win_tab_hint),
            ],
        },
        Part { title: t.hot_corners, card: CardKind::HotCorners, rows: corners.into() },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::settings_strings;

    #[test]
    fn every_switch_flips_and_every_choice_is_kept() {
        for language in [Language::EnUs, Language::PtBr] {
            let mut prefs = MissionControlPreferences::default();
            for part in parts(settings_strings(language)) {
                for row in part.rows {
                    match row {
                        Row::Switch(Control::Mission(control), label, _) => {
                            let (before, dimmed) = control.toggle_state(&prefs).expect(label);
                            assert!(!dimmed);
                            control.activate(&mut prefs);
                            assert_eq!(control.toggle_state(&prefs).unwrap().0, !before, "{label}");
                            control.activate(&mut prefs);
                        }
                        Row::List(_, label, choices) => {
                            assert!(!choices.is_empty());
                            for (control, name) in choices {
                                let Control::Mission(control) = control else {
                                    panic!("{label}");
                                };
                                assert!(!name.is_empty());
                                control.activate(&mut prefs);
                                assert!(control.is_chosen(&prefs), "{label}: {name}");
                            }
                        }
                        _ => panic!("another page's row"),
                    }
                }
            }
        }
    }

    #[test]
    fn by_default_no_corner_acts_and_the_keys_are_the_macs() {
        let prefs = MissionControlPreferences::default();
        for corner in ScreenCorner::ALL {
            assert!(MissionControl::Corner(corner, HotCornerAction::Nothing).is_chosen(&prefs));
        }
        assert!(MissionControl::Keys(MissionControlKeys::CtrlArrows).is_chosen(&prefs));
        assert_eq!(MissionControl::WinTab.toggle_state(&prefs), Some((false, false)));
    }
}
