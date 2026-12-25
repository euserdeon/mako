use serde::{Deserialize, Serialize};

/// Platform-agnostic identifier for a top-level native window (e.g. Win32 `HWND` as `u64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowId(pub u64);

/// Pixels that are the ones of the last frame in another place: what `area` showed goes `dx` and
/// `dy` pixels further in it, and what goes out of it is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovedPixels {
    pub area: ScreenRect,
    pub dx: i32,
    pub dy: i32,
}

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

    /// This picture made small enough for its longer side to be at most `max_side`, keeping its
    /// shape: each point is the mean of the part of it that point covers, so it stays smooth.
    /// A picture already that small is returned as it is.
    pub fn fit_within(self, max_side: u32) -> Self {
        let max_side = max_side.max(1);
        let longer = self.width.max(self.height);
        if !self.is_valid() || longer <= max_side {
            return self;
        }
        let scale = max_side as f32 / longer as f32;
        let dw = ((self.width as f32 * scale).round() as u32).clamp(1, max_side);
        let dh = ((self.height as f32 * scale).round() as u32).clamp(1, max_side);
        let (sx, sy) = (
            self.width as f32 / dw as f32,
            self.height as f32 / dh as f32,
        );
        let mut out = Vec::with_capacity((dw * dh) as usize);
        for y in 0..dh {
            let y0 = (y as f32 * sy) as u32;
            let y1 = (((y + 1) as f32 * sy).ceil() as u32).clamp(y0 + 1, self.height);
            for x in 0..dw {
                let x0 = (x as f32 * sx) as u32;
                let x1 = (((x + 1) as f32 * sx).ceil() as u32).clamp(x0 + 1, self.width);
                let mut sum = [0u32; 4];
                for row in y0..y1 {
                    let line = (row * self.width) as usize;
                    for px in &self.bgra_premul[line + x0 as usize..line + x1 as usize] {
                        for (c, slot) in sum.iter_mut().enumerate() {
                            *slot += (px >> (8 * c)) & 0xFF;
                        }
                    }
                }
                let n = (y1 - y0) * (x1 - x0);
                out.push(sum.iter().enumerate().fold(0, |acc, (c, v)| {
                    acc | (((v + n / 2) / n).min(255) << (8 * c))
                }));
            }
        }
        Self::new(dw, dh, out)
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
    /// `true` when the window carries `WS_EX_TOPMOST` (always-on-top windows, floating overlays, PiP).
    pub is_topmost: bool,
}

impl WindowInfo {
    /// What its app is called when nothing else says so.
    pub fn app_name(&self) -> String {
        crate::site_app::site_app_name(&self.app_id)
            .unwrap_or_else(|| display_name_from_exe(&self.exe_path, &self.title))
    }
}

/// Returns whether `wins` contains at least one non-topmost (regular) window.
fn has_regular_window(wins: &[&WindowInfo]) -> bool {
    wins.iter().any(|w| !w.is_topmost)
}

/// Selects the primary window to activate or restore for an application's grouped windows.
///
/// Whenever the app has at least one regular (non-topmost) window, selection is scoped to those
/// regular windows so a floating topmost overlay (such as Picture-in-Picture) never shadows a
/// minimized or background main window. Apps whose only windows are always-on-top (for example
/// Task Manager or VLC pinned on top) fall back to all windows normally.
pub fn primary_app_window<'a>(wins: &[&'a WindowInfo]) -> Option<&'a WindowInfo> {
    let prefer_regular = has_regular_window(wins);
    let mut candidates = wins
        .iter()
        .copied()
        .filter(|w| !prefer_regular || !w.is_topmost);
    let first = candidates.next()?;
    let mut best_visible = (!first.is_minimized).then_some(first);
    if first.is_focused {
        return Some(first);
    }
    for win in candidates {
        if win.is_focused {
            return Some(win);
        }
        if best_visible.is_none() && !win.is_minimized {
            best_visible = Some(win);
        }
    }
    best_visible.or(Some(first))
}

/// Orders an application's window IDs with regular (non-topmost) windows before topmost overlays,
/// preserving relative Z-order within each group.
pub fn order_app_window_ids(wins: &[&WindowInfo]) -> Vec<WindowId> {
    wins.iter()
        .filter(|w| !w.is_topmost)
        .chain(wins.iter().filter(|w| w.is_topmost))
        .map(|w| w.id)
        .collect()
}

/// Whether the application's primary window set holds focus.
///
/// When regular (non-topmost) windows exist, focus on a floating topmost overlay alone does not
/// mark the app's main window as active.
pub fn app_windows_focused(wins: &[&WindowInfo]) -> bool {
    let prefer_regular = has_regular_window(wins);
    wins.iter()
        .filter(|w| !prefer_regular || !w.is_topmost)
        .any(|w| w.is_focused)
}

/// Whether all of the application's primary windows are minimized.
///
/// When regular (non-topmost) windows exist, a visible topmost overlay (such as PiP) does not
/// mask that every main window of the app is minimized.
pub fn app_windows_all_minimized(wins: &[&WindowInfo]) -> bool {
    let prefer_regular = has_regular_window(wins);
    wins.iter()
        .filter(|w| !prefer_regular || !w.is_topmost)
        .all(|w| w.is_minimized)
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
        // Its window is titled after the page in front, never after itself.
        "mako-sonari" => "Sonari".to_string(),
        "mako-notes" => "Notes".to_string(),
        "mako-media" => "Media".to_string(),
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
    fn a_picture_fits_within_a_side_keeping_its_shape_and_its_colour() {
        let wide = IconBitmap::new(1920, 1080, vec![0xFF_20_40_60; 1920 * 1080]);
        let small = wide.fit_within(111);
        assert_eq!((small.width, small.height), (111, 62));
        assert!(small.bgra_premul.iter().all(|&px| px == 0xFF_20_40_60));
        let tall = IconBitmap::new(90, 300, vec![0x80_40_40_40; 90 * 300]).fit_within(100);
        assert_eq!((tall.width, tall.height), (30, 100));
        assert!(tall.bgra_premul.iter().all(|&px| px == 0x80_40_40_40));
    }

    #[test]
    fn a_picture_fitted_is_smooth_and_one_already_small_stays_as_it_was() {
        // Black and white columns, one point each, average to grey.
        let stripes: Vec<u32> = (0..400 * 10u32)
            .map(|i| 0xFF_00_00_00 | (0x00_FF_FF_FF * ((i + 1) % 2)))
            .collect();
        let grey = IconBitmap::new(400, 10, stripes).fit_within(100);
        assert_eq!((grey.width, grey.height), (100, 3));
        assert!(grey.bgra_premul.iter().all(|&px| px == 0xFF_80_80_80), "{:x}", grey.bgra_premul[0]);
        let tiny = IconBitmap::new(3, 2, vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(tiny.clone().fit_within(64), tiny);
    }

    #[test]
    fn an_installer_is_named_after_its_window_or_its_file() {
        let unpacked = r"C:\Users\me\AppData\Local\Temp\is-1A2B3.tmp\setup.tmp";
        assert_eq!(display_name_from_exe(unpacked, "Setup - Fixture"), "Setup - Fixture");
        let long = "Setup - Fixture with a long name version 1.2.3";
        assert_eq!(display_name_from_exe(unpacked, long), "Setup");
        assert_eq!(display_name_from_exe(r"C:\Downloads\fixture.exe", long), "Fixture");
    }

    #[test]
    fn sonari_keeps_its_own_name_whatever_page_is_open() {
        let exe = r"C:\Program Files\Mako\mako-sonari.exe";
        for title in ["YouTube", "Release TikTok-Now v2.2.0 \u{b7} a title longer than a name", ""] {
            assert_eq!(display_name_from_exe(exe, title), "Sonari");
        }
    }

    #[test]
    fn only_programs_in_a_temporary_folder_run_from_temp() {
        assert!(runs_from_temp(r"C:\Users\me\AppData\Local\Temp\is-1A2B3.tmp\setup.tmp"));
        assert!(runs_from_temp(r"C:\WINDOWS\TEMP\setup.exe"));
        assert!(!runs_from_temp(r"C:\Downloads\setup.exe"));
        assert!(!runs_from_temp(r"C:\Apps\Temperature\temp.exe"));
        assert!(!runs_from_temp(""));
    }

    fn mk_win(id: u64, focused: bool, minimized: bool, topmost: bool) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            title: format!("Window {id}"),
            exe_path: r"C:\Apps\chrome.exe".to_string(),
            app_id: "chrome".to_string(),
            class_name: "Chrome_WidgetWin_1".to_string(),
            pid: 100,
            is_visible: true,
            is_minimized: minimized,
            is_focused: focused,
            is_tool_window: false,
            is_app_window: false,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: topmost,
        }
    }

    #[test]
    fn regular_window_beats_topmost_overlay_even_when_main_is_minimized_or_pip_is_focused() {
        let pip_unfocused = mk_win(1, false, false, true);
        let pip_focused = mk_win(1, true, false, true);
        let main_minimized = mk_win(2, false, true, false);
        let main_background = mk_win(3, false, false, false);

        // EnumWindows visits topmost PiP before the minimized main window.
        let minimized_pair = [&pip_unfocused, &main_minimized];
        assert_eq!(primary_app_window(&minimized_pair).map(|w| w.id), Some(WindowId(2)));
        assert!(app_windows_all_minimized(&minimized_pair));
        assert!(!app_windows_focused(&minimized_pair));
        assert_eq!(order_app_window_ids(&minimized_pair), vec![WindowId(2), WindowId(1)]);

        // Clicking PiP focuses it, but the app's primary target is still its main window.
        let focused_pip_pair = [&pip_focused, &main_minimized];
        assert_eq!(primary_app_window(&focused_pip_pair).map(|w| w.id), Some(WindowId(2)));
        assert!(app_windows_all_minimized(&focused_pip_pair));
        assert!(!app_windows_focused(&focused_pip_pair));

        // Among regular windows, visible beats minimized and focused beats both.
        let main_focused = mk_win(4, true, false, false);
        let mixed = [&pip_unfocused, &main_minimized, &main_background];
        assert_eq!(primary_app_window(&mixed).map(|w| w.id), Some(WindowId(3)));
        assert!(!app_windows_all_minimized(&mixed));
        let with_focused = [&pip_unfocused, &main_minimized, &main_background, &main_focused];
        assert_eq!(primary_app_window(&with_focused).map(|w| w.id), Some(WindowId(4)));
        assert!(app_windows_focused(&with_focused));
    }

    #[test]
    fn solo_always_on_top_app_keeps_normal_selection_and_state() {
        let aot_open = mk_win(10, false, false, true);
        let aot_focused = mk_win(11, true, false, true);
        let aot_minimized = mk_win(12, false, true, true);

        let only_open = [&aot_open];
        assert_eq!(primary_app_window(&only_open).map(|w| w.id), Some(WindowId(10)));
        assert!(!app_windows_all_minimized(&only_open));
        assert!(!app_windows_focused(&only_open));

        let both = [&aot_minimized, &aot_focused];
        assert_eq!(primary_app_window(&both).map(|w| w.id), Some(WindowId(11)));
        assert!(!app_windows_all_minimized(&both));
        assert!(app_windows_focused(&both));

        let only_min = [&aot_minimized];
        assert_eq!(primary_app_window(&only_min).map(|w| w.id), Some(WindowId(12)));
        assert!(app_windows_all_minimized(&only_min));
    }

    #[test]
    fn display_name_recognizes_mako_media() {
        assert_eq!(
            display_name_from_exe(r"C:\Program Files\Mako\mako-media.exe", "movie.mkv"),
            "Media"
        );
    }
}
