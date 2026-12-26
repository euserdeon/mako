//! Settings → Default Apps: chooses which Windows apps, shortcuts and shell surfaces Mako
//! replaces, and offers a one-click reset back to Windows defaults without quitting Mako.

use shell_core::DefaultsPreferences;
use shell_core::i18n::{SettingsStrings, fill};

use super::desktop_page::DesktopControl;
use super::clips_card;
use super::layout::{CardKind, Control, DynamicSubtitle, GeneralState, Popup};
use crate::emoji::{PackState, pack};

/// What there is on this PC of Google's emojis, as the pane shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum EmojiPack {
    #[default]
    Missing,
    /// How much of them is here, out of a hundred.
    Coming(u8),
    Failed,
    Ready,
}

impl From<PackState> for EmojiPack {
    fn from(state: PackState) -> Self {
        match state {
            PackState::Missing => Self::Missing,
            PackState::Downloading(portion) => Self::Coming((portion * 100.0) as u8),
            PackState::Failed => Self::Failed,
            PackState::Ready => Self::Ready,
        }
    }
}

impl EmojiPack {
    pub fn now() -> Self {
        pack::state().into()
    }

    pub fn says(self, t: &SettingsStrings) -> String {
        match self {
            Self::Missing => fill(t.defaults_emoji_pack_free, &[&pack::MEGABYTES]),
            Self::Coming(percent) => fill(t.defaults_emoji_pack_coming, &[&percent]),
            Self::Failed => t.defaults_emoji_pack_failed.to_string(),
            Self::Ready => fill(t.defaults_emoji_pack_here, &[&pack::MEGABYTES]),
        }
    }

    /// What its button does.
    pub fn button(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Missing => t.defaults_emoji_download,
            Self::Coming(_) => t.defaults_emoji_cancel,
            Self::Failed => t.defaults_emoji_again,
            Self::Ready => t.defaults_emoji_remove,
        }
    }
}

/// Controls owned exclusively by the Default Apps pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DefaultsControl {
    /// Intercept `Win+E` to open Mako Finder.
    FinderWinE,
    /// Open folders from Mako surfaces (Desktop, Stacks, Spotlight) in Mako Finder.
    FinderMakoFolders,
    /// Switch: Finder in the place of Windows' Open and Save dialogs, in every app.
    FinderEveryApp,
    /// Register Mako Finder as the per-user Windows folder handler (`HKCU`).
    FinderSystem,
    /// Intercept `Ctrl+Shift+Esc` to open Mako Activity Monitor.
    ActivityShortcut,
    /// Intercept the keyboard's Calculator key (`VK_LAUNCH_APP2`) to open Mako Calculator.
    CalculatorKey,
    /// Register Mako Activity Monitor as the Windows Task Manager IFEO debugger (`HKLM`).
    ActivitySystem,
    /// Register Mako Media in `HKCU` for Windows Open With and Default Apps.
    MediaSystem,
    /// Intercept `Win+.` to open Mako's emojis.
    EmojiKey,
    /// Download Google's emojis, give that up, or delete them.
    EmojiPack,
    /// Show Google's emojis in place of Windows'.
    EmojiNoto,
    /// Turn off Explorer, Task Manager and emoji overrides and restore Windows defaults.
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
            Self::FinderEveryApp => (prefs.finder_in_every_app, false),
            Self::FinderSystem => (
                general.finder_system_default,
                !general.finder_available && !general.finder_system_default,
            ),
            Self::ActivityShortcut => (prefs.activity_ctrl_shift_esc, false),
            Self::CalculatorKey => (prefs.calculator_key, false),
            Self::ActivitySystem => (
                general.activity_system_default,
                !general.activity_available && !general.activity_system_default,
            ),
            Self::MediaSystem => (
                general.media_system_default,
                !general.media_available && !general.media_system_default,
            ),
            Self::EmojiKey => (prefs.emoji_win_dot, false),
            Self::EmojiNoto => {
                let here = general.emoji_pack == EmojiPack::Ready;
                (prefs.emoji_noto && here, !here)
            }
            Self::EmojiPack | Self::RestoreWindows => return None,
        })
    }

    /// Toggles runtime `DefaultsPreferences` switches. OS-backed switches (`FinderSystem`,
    /// `ActivitySystem`, `RestoreWindows`) and the emojis' download are handled in `settings::mod`.
    pub fn toggle_runtime(self, prefs: &mut DefaultsPreferences) -> bool {
        match self {
            Self::FinderWinE => prefs.finder_win_e = !prefs.finder_win_e,
            Self::FinderMakoFolders => {
                prefs.finder_for_mako_folders = !prefs.finder_for_mako_folders;
            }
            Self::FinderEveryApp => prefs.finder_in_every_app = !prefs.finder_in_every_app,
            Self::ActivityShortcut => {
                prefs.activity_ctrl_shift_esc = !prefs.activity_ctrl_shift_esc;
            }
            Self::CalculatorKey => prefs.calculator_key = !prefs.calculator_key,
            Self::EmojiKey => prefs.emoji_win_dot = !prefs.emoji_win_dot,
            Self::EmojiNoto => prefs.emoji_noto = !prefs.emoji_noto,
            Self::FinderSystem
            | Self::ActivitySystem
            | Self::MediaSystem
            | Self::EmojiPack
            | Self::RestoreWindows => return false,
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
    List {
        id: Popup,
        label: &'static str,
        choices: Vec<(Control, &'static str)>,
    },
    Action {
        control: Control,
        label: &'static str,
        subtitle: &'static str,
        /// In place of `subtitle`, when it changes.
        dynamic_sub: Option<DynamicSubtitle>,
        button: &'static str,
        width: f32,
    },
}

pub(super) fn parts(t: &'static SettingsStrings) -> [Part; 7] {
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
                    Control::Defaults(DefaultsControl::FinderEveryApp),
                    t.defaults_finder_every_app,
                    t.defaults_finder_every_app_hint,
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
            title: t.defaults_media_section,
            card: CardKind::DefaultsMedia,
            rows: vec![sw(
                Control::Defaults(DefaultsControl::MediaSystem),
                t.defaults_media_system,
                t.defaults_media_system_hint,
            )],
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
                sw(
                    Control::Defaults(DefaultsControl::CalculatorKey),
                    t.defaults_calculator_key,
                    t.defaults_calculator_key_hint,
                ),
            ],
        },
        clips_card::part(t),
        Part {
            title: t.defaults_emoji_section,
            card: CardKind::DefaultsEmoji,
            rows: vec![
                sw(
                    Control::Defaults(DefaultsControl::EmojiKey),
                    t.defaults_emoji_key,
                    t.defaults_emoji_key_hint,
                ),
                Row::Action {
                    control: Control::Defaults(DefaultsControl::EmojiPack),
                    label: t.defaults_emoji_pack,
                    subtitle: "",
                    dynamic_sub: Some(DynamicSubtitle::EmojiPack),
                    button: t.defaults_emoji_download,
                    // Room for the longest thing it says.
                    width: 128.0,
                },
                sw(
                    Control::Defaults(DefaultsControl::EmojiNoto),
                    t.defaults_emoji_noto,
                    t.defaults_emoji_noto_hint,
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
                dynamic_sub: None,
                button: t.defaults_restore_button,
                width: 92.0,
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

        assert_eq!(
            DefaultsControl::CalculatorKey.toggle_state(&prefs, missing_bins),
            Some((false, false))
        );
        assert!(DefaultsControl::CalculatorKey.toggle_runtime(&mut prefs));
        assert!(prefs.calculator_key);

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
        assert_eq!(
            DefaultsControl::MediaSystem.toggle_state(&prefs, missing_bins),
            Some((false, true))
        );

        let active_while_missing = GeneralState {
            finder_system_default: true,
            activity_system_default: true,
            media_system_default: true,
            finder_available: false,
            activity_available: false,
            media_available: false,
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
            DefaultsControl::MediaSystem.toggle_state(&prefs, active_while_missing),
            Some((true, false))
        );

        // Google's emojis can be asked for only once they are here; what was chosen is kept.
        assert_eq!(DefaultsControl::EmojiNoto.toggle_state(&prefs, missing_bins), Some((false, true)));
        let here = GeneralState { emoji_pack: EmojiPack::Ready, ..missing_bins };
        assert_eq!(DefaultsControl::EmojiNoto.toggle_state(&prefs, here), Some((true, false)));
        assert!(DefaultsControl::EmojiNoto.toggle_runtime(&mut prefs));
        assert_eq!(DefaultsControl::EmojiNoto.toggle_state(&prefs, here), Some((false, false)));
        assert!(DefaultsControl::EmojiKey.toggle_runtime(&mut prefs));
        assert_eq!(DefaultsControl::EmojiKey.toggle_state(&prefs, here), Some((false, false)));

        assert_eq!(
            DefaultsControl::RestoreWindows.toggle_state(&prefs, missing_bins),
            None
        );
        assert!(!DefaultsControl::RestoreWindows.toggle_runtime(&mut prefs));
    }

    #[test]
    fn page_parts_populate_every_section_in_every_language() {
        for lang in Language::ALL {
            let sections = parts(settings_strings(lang));
            assert!(sections.iter().all(|part| !part.title.is_empty() && !part.rows.is_empty()));
        }
    }
}
