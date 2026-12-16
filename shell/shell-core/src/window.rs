use serde::{Deserialize, Serialize};

/// Platform-agnostic identifier for a top-level native window (e.g. Win32 `HWND` as `u64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowId(pub u64);

/// Axis-aligned rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Geometry and DPI scale of a display monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMetrics {
    pub screen_rect: ScreenRect,
    pub work_area: ScreenRect,
    pub dpi_scale: f32,
}

impl Default for MonitorMetrics {
    fn default() -> Self {
        Self {
            screen_rect: ScreenRect::new(0, 0, 1920, 1080),
            work_area: ScreenRect::new(0, 0, 1920, 1040),
            dpi_scale: 1.0,
        }
    }
}

/// Premultiplied 32-bit ARGB (`0xAARRGGBB`, matching little-endian BGRA DIB memory) icon bitmap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra_premul: Vec<u32>,
}

impl IconBitmap {
    pub fn new(width: u32, height: u32, bgra_premul: Vec<u32>) -> Self {
        debug_assert_eq!(bgra_premul.len(), (width as usize) * (height as usize));
        Self {
            width,
            height,
            bgra_premul,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.bgra_premul.len() == (self.width as usize) * (self.height as usize)
    }
}

/// Snapshot of a top-level native window reported by a platform `WindowTracker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: WindowId,
    pub title: String,
    pub exe_path: String,
    pub app_id: String,
    pub class_name: String,
    pub pid: u32,
    pub is_visible: bool,
    pub is_minimized: bool,
    pub is_focused: bool,
    pub is_tool_window: bool,
    pub is_app_window: bool,
    pub is_cloaked: bool,
    pub has_owner: bool,
    pub is_no_activate: bool,
    /// `true` for raw `WS_POPUP` windows lacking caption/frame/minimize/maximize chrome (menus, flyouts).
    pub is_bare_popup: bool,
}

/// Normalizes an executable path (or title fallback) into a stable lowercase grouping key.
pub fn normalize_app_id(exe_path: &str, fallback_title: &str) -> String {
    let trimmed = exe_path.trim().trim_matches('"');
    if !trimmed.is_empty() {
        let base = trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        let stem = base.strip_suffix(".exe").unwrap_or(&base);
        if !stem.is_empty() {
            return stem.to_string();
        }
    }
    let fallback = fallback_title.trim().to_ascii_lowercase();
    if !fallback.is_empty() {
        fallback
    } else {
        "unknown".to_string()
    }
}

/// A program run out of the folder for temporary files, as installers unpack themselves to: it is
/// gone once it ends, so there is nothing to open again.
pub(crate) fn runs_from_temp(exe_path: &str) -> bool {
    let mut folders = exe_path.trim().trim_matches('"').rsplit(['\\', '/']).skip(1);
    folders.any(|folder| folder.eq_ignore_ascii_case("temp") || folder.eq_ignore_ascii_case("tmp"))
}

/// Derives a friendly display name from an executable path when no pinned label exists.
pub fn display_name_from_exe(exe_path: &str, title: &str) -> String {
    let id = normalize_app_id(exe_path, title);
    match id.as_str() {
        "mako-finder" => "Finder".to_string(),
        "mako-calendar" => "Calendar".to_string(),
        "explorer" => "Explorer".to_string(),
        "msedge" => "Microsoft Edge".to_string(),
        "chrome" => "Google Chrome".to_string(),
        "firefox" => "Firefox".to_string(),
        "code" => "VS Code".to_string(),
        "notepad" => "Notepad".to_string(),
        "powershell" => "PowerShell".to_string(),
        "pwsh" => "PowerShell".to_string(),
        "windowsterminal" | "wt" => "Terminal".to_string(),
        "cmd" => "Command Prompt".to_string(),
        "calc" | "calculatorapp" => "Calculator".to_string(),
        "discord" => "Discord".to_string(),
        "spotify" => "Spotify".to_string(),
        "steam" => "Steam".to_string(),
        _ => {
            if !title.trim().is_empty() && title.chars().count() <= 24 {
                title.trim().to_string()
            } else {
                // Installers run from a `.tmp`: its extension is no part of the name.
                let name = id.strip_suffix(".tmp").unwrap_or(&id);
                let mut chars = name.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => "App".to_string(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installer_is_named_after_its_window_or_its_file() {
        let unpacked = r"C:\Users\me\AppData\Local\Temp\is-1A2B3.tmp\setup.tmp";
        assert_eq!(display_name_from_exe(unpacked, "Setup - Fixture"), "Setup - Fixture");
        let long = "Setup - Fixture with a long name version 1.2.3";
        assert_eq!(display_name_from_exe(unpacked, long), "Setup");
        assert_eq!(display_name_from_exe(r"C:\Downloads\fixture.exe", long), "Fixture");
    }

    #[test]
    fn only_programs_in_a_temporary_folder_run_from_temp() {
        assert!(runs_from_temp(r"C:\Users\me\AppData\Local\Temp\is-1A2B3.tmp\setup.tmp"));
        assert!(runs_from_temp(r"C:\WINDOWS\TEMP\setup.exe"));
        assert!(!runs_from_temp(r"C:\Downloads\setup.exe"));
        assert!(!runs_from_temp(r"C:\Apps\Temperature\temp.exe"));
        assert!(!runs_from_temp(""));
    }
}
