//! The desktop Mako draws in place of Explorer's: what macOS has in the desktop's View Options
//! (`Show View Options`) and in Finder's and System Settings' desktop choices.

use serde::{Deserialize, Serialize};

use crate::i18n::DesktopStrings;

/// `Sort By`: how the items are laid out while they are not in stacks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopSort {
    /// Anywhere: each item stays where it was dropped.
    #[default]
    None,
    /// Where it was dropped, in the nearest free place of the grid.
    SnapToGrid,
    Name,
    Kind,
    LastOpened,
    Added,
    Modified,
    Created,
    Size,
    Tags,
}

impl DesktopSort {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::SnapToGrid,
        Self::Name,
        Self::Kind,
        Self::LastOpened,
        Self::Added,
        Self::Modified,
        Self::Created,
        Self::Size,
        Self::Tags,
    ];

    /// What `Clean Up By` offers.
    pub const CLEAN_UP: [Self; 8] = [
        Self::Name,
        Self::Kind,
        Self::LastOpened,
        Self::Added,
        Self::Modified,
        Self::Created,
        Self::Size,
        Self::Tags,
    ];

    /// Whether the user places the items, rather than an order.
    pub const fn is_free(self) -> bool {
        matches!(self, Self::None | Self::SnapToGrid)
    }

    pub const fn label(self, t: &DesktopStrings) -> &'static str {
        match self {
            Self::None => t.sort_none,
            Self::SnapToGrid => t.snap_to_grid,
            Self::Name => t.by_name,
            Self::Kind => t.by_kind,
            Self::LastOpened => t.by_last_opened,
            Self::Added => t.by_added,
            Self::Modified => t.by_modified,
            Self::Created => t.by_created,
            Self::Size => t.by_size,
            Self::Tags => t.by_tags,
        }
    }
}

/// `Group Stacks By`: what makes the stacks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopStackBy {
    #[default]
    Kind,
    LastOpened,
    Added,
    Modified,
    Created,
    Tags,
}

impl DesktopStackBy {
    pub const ALL: [Self; 6] = [
        Self::Kind,
        Self::LastOpened,
        Self::Added,
        Self::Modified,
        Self::Created,
        Self::Tags,
    ];

    pub const fn label(self, t: &DesktopStrings) -> &'static str {
        match self {
            Self::Kind => t.by_kind,
            Self::LastOpened => t.by_last_opened,
            Self::Added => t.by_added,
            Self::Modified => t.by_modified,
            Self::Created => t.by_created,
            Self::Tags => t.by_tags,
        }
    }
}

/// `Settings → Desktop`, kept in `dock.json` with the rest of the appearance.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopPreferences {
    /// Mako draws the desktop, and Explorer's icons are hidden while it does.
    pub enabled: bool,
    pub use_stacks: bool,
    pub stack_by: DesktopStackBy,
    pub sort_by: DesktopSort,
    /// The side of an icon, in points.
    pub icon_size: f32,
    /// From the tightest grid (`0.0`) to the widest (`1.0`).
    pub grid_spacing: f32,
    /// In points.
    pub text_size: f32,
    /// The names sit to the right of the icons instead of under them.
    pub label_right: bool,
    /// A second line: how many items a folder has, how large a picture is.
    pub item_info: bool,
    /// Pictures and documents show what is in them.
    pub icon_preview: bool,
    pub show_hard_disks: bool,
    pub show_external_disks: bool,
    pub show_optical_disks: bool,
    pub show_servers: bool,
    /// A click on the wallpaper moves the windows out of the way.
    pub click_reveals: bool,
}

impl DesktopPreferences {
    pub const MIN_ICON_SIZE: f32 = 16.0;
    pub const MAX_ICON_SIZE: f32 = 128.0;
    pub const MIN_TEXT_SIZE: f32 = 10.0;
    pub const MAX_TEXT_SIZE: f32 = 16.0;

    /// The same preferences with every number inside what the desktop can draw.
    pub fn sanitize(self) -> Self {
        fn within(value: f32, low: f32, high: f32, otherwise: f32) -> f32 {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                otherwise
            }
        }
        let usual = Self::default();
        Self {
            icon_size: within(
                self.icon_size,
                Self::MIN_ICON_SIZE,
                Self::MAX_ICON_SIZE,
                usual.icon_size,
            ),
            grid_spacing: within(self.grid_spacing, 0.0, 1.0, usual.grid_spacing),
            text_size: within(
                self.text_size,
                Self::MIN_TEXT_SIZE,
                Self::MAX_TEXT_SIZE,
                usual.text_size,
            ),
            ..self
        }
    }
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            use_stacks: false,
            stack_by: DesktopStackBy::Kind,
            sort_by: DesktopSort::None,
            icon_size: 64.0,
            // 54 of the 1 to 100 Finder keeps.
            grid_spacing: 0.535,
            text_size: 12.0,
            label_right: false,
            item_info: false,
            icon_preview: true,
            show_hard_disks: false,
            show_external_disks: true,
            show_optical_disks: true,
            show_servers: false,
            click_reveals: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_file_gets_the_usual_desktop_and_bad_numbers_are_brought_back() {
        let old: DesktopPreferences = serde_json::from_str(r#"{"use_stacks":true}"#).unwrap();
        assert!(old.use_stacks);
        assert!(!old.enabled, "Explorer's icons stay until the user asks");
        assert_eq!(old.icon_size, 64.0);

        let odd = DesktopPreferences {
            icon_size: f32::NAN,
            text_size: 400.0,
            grid_spacing: -3.0,
            ..DesktopPreferences::default()
        }
        .sanitize();
        assert_eq!(
            (odd.icon_size, odd.text_size, odd.grid_spacing),
            (64.0, 16.0, 0.0)
        );
    }

    #[test]
    fn the_desktop_survives_a_round_trip() {
        let desktop = DesktopPreferences {
            enabled: true,
            sort_by: DesktopSort::LastOpened,
            stack_by: DesktopStackBy::Tags,
            label_right: true,
            ..DesktopPreferences::default()
        };
        let text = serde_json::to_string(&desktop).unwrap();
        assert!(text.contains("last_opened"));
        assert_eq!(
            serde_json::from_str::<DesktopPreferences>(&text).unwrap(),
            desktop
        );
    }
}
