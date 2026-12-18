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
    /// Intercept `Ctrl+Shift+Esc` to open Mako Activity Monitor instead of Windows Task Manager.
    pub activity_ctrl_shift_esc: bool,
}

impl Default for DefaultsPreferences {
    fn default() -> Self {
        Self {
            finder_win_e: false,
            finder_for_mako_folders: true,
            activity_ctrl_shift_esc: false,
        }
    }
}

impl DefaultsPreferences {
    /// Whether any global keyboard-hook shortcut managed by this preference block is enabled.
    pub const fn any_shortcut_active(self) -> bool {
        self.finder_win_e || self.activity_ctrl_shift_esc
    }

    /// Returns a configuration that hands File Explorer and Task Manager shortcuts/folders back
    /// to Windows.
    pub const fn windows_defaults() -> Self {
        Self {
            finder_win_e: false,
            finder_for_mako_folders: false,
            activity_ctrl_shift_esc: false,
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
        assert!(!prefs.activity_ctrl_shift_esc);
        assert!(!prefs.any_shortcut_active());
    }

    #[test]
    fn any_shortcut_active_tracks_finder_and_activity_shortcuts() {
        let mut prefs = DefaultsPreferences::default();
        assert!(!prefs.any_shortcut_active());

        prefs.finder_win_e = true;
        assert!(prefs.any_shortcut_active());

        prefs.finder_win_e = false;
        prefs.activity_ctrl_shift_esc = true;
        assert!(prefs.any_shortcut_active());
    }

    #[test]
    fn windows_defaults_turns_off_all_overrides() {
        let prefs = DefaultsPreferences::windows_defaults();
        assert!(!prefs.finder_win_e);
        assert!(!prefs.finder_for_mako_folders);
        assert!(!prefs.activity_ctrl_shift_esc);
        assert!(!prefs.any_shortcut_active());
    }

    #[test]
    fn serde_round_trip_and_missing_fields_use_defaults() {
        let empty: DefaultsPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, DefaultsPreferences::default());

        let partial: DefaultsPreferences =
            serde_json::from_str(r#"{"finder_win_e": true}"#).unwrap();
        assert!(partial.finder_win_e);
        assert!(partial.finder_for_mako_folders);
        assert!(!partial.activity_ctrl_shift_esc);

        let custom = DefaultsPreferences {
            finder_win_e: true,
            finder_for_mako_folders: false,
            activity_ctrl_shift_esc: true,
        };
        let json = serde_json::to_string(&custom).unwrap();
        let decoded: DefaultsPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, custom);
    }
}
