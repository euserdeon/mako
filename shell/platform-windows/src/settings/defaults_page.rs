//! Settings → Default Apps: chooses which Windows apps, shortcuts and shell surfaces Mako
//! replaces, and offers a one-click reset back to Windows defaults without quitting Mako.

use shell_core::DefaultsPreferences;
use shell_core::i18n::SettingsStrings;

use super::desktop_page::DesktopControl;
use super::layout::{CardKind, Control, GeneralState};

/// Controls owned exclusively by the Default Apps pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DefaultsControl {
    /// Intercept `Win+E` to open Mako Finder.
    FinderWinE,
    /// Open folders from Mako surfaces (Desktop, Stacks, Spotlight) in Mako Finder.
    FinderMakoFolders,
    /// Register Mako Finder as the per-user Windows folder handler (`HKCU`).
    FinderSystem,
    /// Intercept `Ctrl+Shift+Esc` to open Mako Activity Monitor.
    ActivityShortcut,
    /// Register Mako Activity Monitor as the Windows Task Manager IFEO debugger (`HKLM`).
    ActivitySystem,
    /// Turn off Explorer and Task Manager overrides and restore Windows defaults.
    RestoreWindows,
}

impl DefaultsControl {
    /// A switch's state, `(on, dimmed)`. Returns `None` for non-switch controls.
    pub fn toggle_state(
        self,
        prefs: &DefaultsPreferences,
        general: GeneralState,
    ) -> Option<(bool, bool)> {
        Some(match self {
            Self::FinderWinE => (prefs.finder_win_e, false),
            Self::FinderMakoFolders => (prefs.finder_for_mako_folders, false),
            Self::FinderSystem => (
                general.finder_system_default,
                !general.finder_available && !general.finder_system_default,
            ),
            Self::ActivityShortcut => (prefs.activity_ctrl_shift_esc, false),
            Self::ActivitySystem => (
                general.activity_system_default,
                !general.activity_available && !general.activity_system_default,
            ),
            Self::RestoreWindows => return None,
        })
    }

    /// Toggles runtime `DefaultsPreferences` switches. OS-backed switches (`FinderSystem`,
    /// `ActivitySystem`, `RestoreWindows`) are handled directly in `settings::mod`.
    pub fn toggle_runtime(self, prefs: &mut DefaultsPreferences) -> bool {
        match self {
            Self::FinderWinE => prefs.finder_win_e = !prefs.finder_win_e,
            Self::FinderMakoFolders => {
                prefs.finder_for_mako_folders = !prefs.finder_for_mako_folders;
            }
            Self::ActivityShortcut => {
                prefs.activity_ctrl_shift_esc = !prefs.activity_ctrl_shift_esc;
            }
            Self::FinderSystem | Self::ActivitySystem | Self::RestoreWindows => return false,
        }
        true
    }
}

/// One card in Settings → Default Apps.
pub(super) struct Part {
    pub title: &'static str,
    pub card: CardKind,
    pub rows: Vec<Row>,
}

pub(super) enum Row {
    Switch {
        control: Control,
        label: &'static str,
        subtitle: &'static str,
    },
    Action {
        control: Control,
        label: &'static str,
        subtitle: &'static str,
        button: &'static str,
    },
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 4] {
    let sw = |control, label, subtitle| Row::Switch {
        control,
        label,
        subtitle,
    };
    [
        Part {
            title: t.defaults_file_manager,
            card: CardKind::DefaultsFileManager,
            rows: vec![
                sw(
                    Control::Defaults(DefaultsControl::FinderWinE),
                    t.defaults_finder_win_e,
                    t.defaults_finder_win_e_hint,
                ),
                sw(
                    Control::Defaults(DefaultsControl::FinderMakoFolders),
                    t.defaults_finder_mako_folders,
                    t.defaults_finder_mako_folders_hint,
                ),
                sw(
                    Control::Defaults(DefaultsControl::FinderSystem),
                    t.defaults_finder_system,
                    t.defaults_finder_system_hint,
                ),
            ],
        },
        Part {
            title: t.defaults_activity_section,
            card: CardKind::DefaultsActivity,
            rows: vec![
                sw(
                    Control::Defaults(DefaultsControl::ActivityShortcut),
                    t.defaults_activity_shortcut,
                    t.defaults_activity_shortcut_hint,
                ),
                sw(
                    Control::Defaults(DefaultsControl::ActivitySystem),
                    t.defaults_activity_system,
                    t.defaults_activity_system_hint,
                ),
            ],
        },
        Part {
            title: t.defaults_shell_section,
            card: CardKind::DefaultsShell,
            rows: vec![
                sw(
                    Control::GeneralReplaceTaskbar,
                    t.general_replace_taskbar,
                    t.general_replace_taskbar_hint,
                ),
                sw(
                    Control::Desktop(DesktopControl::Enabled),
                    t.desktop_draw,
                    t.desktop_draw_hint,
                ),
                sw(
                    Control::ToggleLauncherKey,
                    t.launcher_key,
                    t.launcher_key_hint,
                ),
                sw(
                    Control::ToggleWindowSwitcher,
                    t.window_switcher,
                    t.window_switcher_hint,
                ),
                sw(
                    Control::ToggleWindowTiling,
                    t.window_tiling,
                    t.window_tiling_hint,
                ),
                sw(Control::ToggleSystemHud, t.system_hud, t.system_hud_hint),
                sw(Control::ToggleMediaHud, t.media_hud, t.media_hud_hint),
                sw(
                    Control::ToggleWindowButtons,
                    t.window_buttons_left,
                    t.window_buttons_left_hint,
                ),
            ],
        },
        Part {
            title: t.defaults_reset_section,
            card: CardKind::DefaultsRecovery,
            rows: vec![Row::Action {
                control: Control::Defaults(DefaultsControl::RestoreWindows),
                label: t.defaults_restore_windows,
                subtitle: t.defaults_restore_windows_hint,
                button: t.defaults_restore_button,
            }],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::settings_strings;

    #[test]
    fn runtime_switches_flip_cleanly_and_system_switches_dim_when_binary_missing() {
        let mut prefs = DefaultsPreferences::default();
        let missing_bins = GeneralState::default();

        assert_eq!(
            DefaultsControl::FinderWinE.toggle_state(&prefs, missing_bins),
            Some((false, false))
        );
        assert!(DefaultsControl::FinderWinE.toggle_runtime(&mut prefs));
        assert!(prefs.finder_win_e);

        assert!(DefaultsControl::FinderMakoFolders.toggle_runtime(&mut prefs));
        assert!(!prefs.finder_for_mako_folders);

        assert!(DefaultsControl::ActivityShortcut.toggle_runtime(&mut prefs));
        assert!(prefs.activity_ctrl_shift_esc);

        // Missing sibling binaries dim off-state OS switches, but keep an already-on switch
        // undimmed so the user can always turn it off.
        assert_eq!(
            DefaultsControl::FinderSystem.toggle_state(&prefs, missing_bins),
            Some((false, true))
        );
        assert_eq!(
            DefaultsControl::ActivitySystem.toggle_state(&prefs, missing_bins),
            Some((false, true))
        );

        let active_while_missing = GeneralState {
            finder_system_default: true,
            activity_system_default: true,
            finder_available: false,
            activity_available: false,
            ..GeneralState::default()
        };
        assert_eq!(
            DefaultsControl::FinderSystem.toggle_state(&prefs, active_while_missing),
            Some((true, false))
        );
        assert_eq!(
            DefaultsControl::ActivitySystem.toggle_state(&prefs, active_while_missing),
            Some((true, false))
        );

        assert_eq!(
            DefaultsControl::RestoreWindows.toggle_state(&prefs, missing_bins),
            None
        );
        assert!(!DefaultsControl::RestoreWindows.toggle_runtime(&mut prefs));
    }

    #[test]
    fn page_parts_populate_all_four_sections_in_both_languages() {
        for lang in Language::ALL {
            let sections = parts(settings_strings(lang));
            assert_eq!(sections.len(), 4);
            assert!(sections.iter().all(|part| !part.title.is_empty() && !part.rows.is_empty()));
        }
    }
}
