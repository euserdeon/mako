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
                let mut chars = id.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => "App".to_string(),
                }
            }
        }
    }
}
