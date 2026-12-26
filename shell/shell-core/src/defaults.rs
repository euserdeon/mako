//! User choices for which Windows apps and shortcuts Mako replaces.
//!
//! Runtime toggles live in `dock.json` (and stream live over IPC inside [`crate::Appearance`]).
//! OS-level registrations (`HKCU` folder handler and `IFEO` `taskmgr.exe` override) live in the
//! Windows registry so Settings always reflects the real system state.

use serde::{Deserialize, Serialize};

const fn default_true() -> bool {
    true
}

/// Runtime default-app and shortcut overrides kept in `dock.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultsPreferences {
    /// Intercept `Win+E` to open Mako Finder instead of Windows File Explorer.
    pub finder_win_e: bool,
    /// Open folders from Mako surfaces (Desktop, Stacks, Spotlight) in Mako Finder rather than
    /// Windows File Explorer.
    #[serde(default = "default_true")]
    pub finder_for_mako_folders: bool,
    /// Open Mako Finder in the place of Windows' dialogs to open and save, in every app.
    #[serde(default = "default_true")]
    pub finder_in_every_app: bool,
    /// Intercept `Ctrl+Shift+Esc` to open Mako Activity Monitor instead of Windows Task Manager.
    pub activity_ctrl_shift_esc: bool,
    /// Intercept the keyboard's Calculator key (`VK_LAUNCH_APP2`) to open Mako Calculator.
    pub calculator_key: bool,
    /// Intercept `Win+.` to open Mako's emoji picker. Windows keeps its own at `Win+;`.
    #[serde(default = "default_true")]
    pub emoji_win_dot: bool,
    /// Draw the picker's emojis with Google's Noto 3D once it is downloaded.
    #[serde(default = "default_true")]
    pub emoji_noto: bool,
}

impl Default for DefaultsPreferences {
    fn default() -> Self {
        Self {
            finder_win_e: false,
            finder_for_mako_folders: true,
            finder_in_every_app: true,
            activity_ctrl_shift_esc: false,
            calculator_key: false,
            emoji_win_dot: true,
            emoji_noto: true,
        }
    }
}

impl DefaultsPreferences {
    /// Whether any global keyboard-hook shortcut managed by this preference block is enabled.
    pub const fn any_shortcut_active(self) -> bool {
        self.finder_win_e
            || self.activity_ctrl_shift_esc
            || self.calculator_key
            || self.emoji_win_dot
    }

    /// Returns a configuration that hands File Explorer, Task Manager and emoji shortcuts and
    /// folders back to Windows. How the emojis look is no default of Windows: it stays.
    pub const fn windows_defaults(self) -> Self {
        Self {
            finder_win_e: false,
            finder_for_mako_folders: false,
            finder_in_every_app: false,
            activity_ctrl_shift_esc: false,
            calculator_key: false,
            emoji_win_dot: false,
            emoji_noto: self.emoji_noto,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preserves_mako_folders_and_keeps_system_shortcuts_opt_in() {
        let prefs = DefaultsPreferences::default();
        assert!(!prefs.finder_win_e);
        assert!(prefs.finder_for_mako_folders);
        assert!(prefs.finder_in_every_app);
        assert!(!prefs.activity_ctrl_shift_esc);
        assert!(!prefs.calculator_key);
    }

    #[test]
    fn the_emoji_picker_is_there_from_the_start() {
        // Windows keeps its own at `Win+;`, so nothing is lost with it.
        let prefs = DefaultsPreferences::default();
        assert!(prefs.emoji_win_dot && prefs.emoji_noto);
        assert!(prefs.any_shortcut_active());
    }

    #[test]
    fn any_shortcut_active_tracks_every_shortcut() {
        let mut prefs = DefaultsPreferences::default().windows_defaults();
        assert!(!prefs.any_shortcut_active());

        prefs.finder_win_e = true;
        assert!(prefs.any_shortcut_active());

        prefs.finder_win_e = false;
        prefs.activity_ctrl_shift_esc = true;
        assert!(prefs.any_shortcut_active());

        prefs.activity_ctrl_shift_esc = false;
        prefs.calculator_key = true;
        assert!(prefs.any_shortcut_active());

        prefs.calculator_key = false;
        prefs.emoji_win_dot = true;
        assert!(prefs.any_shortcut_active());
    }

    #[test]
    fn windows_defaults_turns_off_all_overrides() {
        for emoji_noto in [true, false] {
            let prefs = DefaultsPreferences {
                emoji_noto,
                ..Default::default()
            }
            .windows_defaults();
            assert!(!prefs.finder_win_e);
            assert!(!prefs.finder_for_mako_folders);
            assert!(!prefs.finder_in_every_app);
            assert!(!prefs.activity_ctrl_shift_esc);
            assert!(!prefs.calculator_key);
            assert!(!prefs.emoji_win_dot);
            assert!(!prefs.any_shortcut_active());
            // How the emojis look is the user's, and no override of Windows.
            assert_eq!(prefs.emoji_noto, emoji_noto);
        }
    }

    #[test]
    fn serde_round_trip_and_missing_fields_use_defaults() {
        let empty: DefaultsPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, DefaultsPreferences::default());

        let partial: DefaultsPreferences =
            serde_json::from_str(r#"{"finder_win_e": true}"#).unwrap();
        assert!(partial.finder_win_e);
        assert!(partial.finder_for_mako_folders);
        assert!(partial.finder_in_every_app);
        assert!(!partial.activity_ctrl_shift_esc);
        assert!(!partial.calculator_key);
        assert!(partial.emoji_win_dot && partial.emoji_noto);

        let custom = DefaultsPreferences {
            finder_win_e: true,
            finder_for_mako_folders: false,
            finder_in_every_app: false,
            activity_ctrl_shift_esc: true,
            calculator_key: true,
            emoji_win_dot: false,
            emoji_noto: false,
        };
        let json = serde_json::to_string(&custom).unwrap();
        let decoded: DefaultsPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, custom);
    }
}
