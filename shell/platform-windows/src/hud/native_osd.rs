//! Clean, zero-injection suppression of the native Windows 10/11 volume & brightness flyout
//! while Mako's Liquid Glass System HUD is active.
//!
//! Invoked strictly on-demand when Mako's HUD triggers (0% CPU at idle). Never injects into
//! Explorer or `ShellHost`, and applies strict class/title/geometry guards so unrelated Shell
//! windows (Start, Quick Settings, Task Switcher, etc.) are never touched.

use shell_core::MonitorMetrics;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE, ShowWindowAsync,
    WS_EX_TOPMOST,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

/// Pure geometry/identity classifier for Windows 11's modern XAML hardware flyout
/// (`XamlExplorerHostIslandWindow` / `ShellHost` OSD pill).
pub(crate) fn is_modern_osd_pill(
    class_name: &str,
    title: &str,
    process_exe_lower: &str,
    topmost: bool,
    rect: (i32, i32, i32, i32), // (left, top, right, bottom)
    monitor: MonitorMetrics,
) -> bool {
    let is_shell_host = process_exe_lower.ends_with("\\explorer.exe")
        || process_exe_lower.ends_with("\\shellhost.exe")
        || process_exe_lower.ends_with("\\shellexperiencehost.exe");
    if !is_shell_host || !topmost {
        return false;
    }

    let is_xaml_island = class_name.eq_ignore_ascii_case("XamlExplorerHostIslandWindow")
        || (process_exe_lower.ends_with("\\shellhost.exe")
            && class_name.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow"));
    if !is_xaml_island {
        return false;
    }

    // Reject named shell surfaces (Task Switcher, Start, Quick Settings, Search, etc.).
    let title_trimmed = title.trim();
    if !title_trimmed.is_empty()
        && !title_trimmed.eq_ignore_ascii_case("HardwareConfirmator")
        && !title_trimmed.eq_ignore_ascii_case("DesktopWindowXamlSource")
    {
        return false;
    }

    let (l, t, r, b) = rect;
    let scale = monitor.dpi_scale.max(0.75);
    let width_dip = (r - l) as f32 / scale;
    let height_dip = (b - t) as f32 / scale;
    if !(120.0..=460.0).contains(&width_dip) || !(36.0..=160.0).contains(&height_dip) {
        return false;
    }

    let mon = monitor.screen_rect;
    let mon_cx = mon.x as f32 + mon.width as f32 * 0.5;
    let win_cx = (l + r) as f32 * 0.5;
    if (win_cx - mon_cx).abs() > 100.0 * scale {
        return false;
    }

    let mon_bottom = (mon.y + mon.height) as f32;
    let in_lower_half = (t as f32) >= mon.y as f32 + mon.height as f32 * 0.55;
    let near_bottom = (b as f32) >= mon_bottom - 260.0 * scale && (b as f32) <= mon_bottom + 16.0 * scale;
    in_lower_half && near_bottom
}

fn process_image_lower(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Read-only limited query handle closed immediately before return.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .is_ok();
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
    ok.then(|| String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase())
}

/// Hides any currently visible native Windows volume/brightness OSD flyout on `monitor`.
/// Returns how many native OSD windows were hidden.
pub(crate) fn suppress_native_osd(monitor: MonitorMetrics) -> usize {
    struct Ctx {
        monitor: MonitorMetrics,
        hidden: usize,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to `Ctx` on the stack of `suppress_native_osd`.
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut cls_buf = [0u16; 128];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) }.max(0) as usize;
        if cls_len == 0 {
            return BOOL(1);
        }
        let class_name = String::from_utf16_lossy(&cls_buf[..cls_len]);

        // Path 1: Classic Windows 10 / early Windows 11 `NativeHWNDHost` -> `DirectUIHWND` OSD.
        if class_name.eq_ignore_ascii_case("NativeHWNDHost") {
            let has_dui = unsafe {
                FindWindowExW(Some(hwnd), None, w!("DirectUIHWND"), PCWSTR::null())
            }
            .is_ok_and(|child| !child.is_invalid());
            if has_dui {
                let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
                ctx.hidden += 1;
            }
            return BOOL(1);
        }

        // Fast reject everything that isn't a candidate XAML host window.
        if !class_name.eq_ignore_ascii_case("XamlExplorerHostIslandWindow")
            && !class_name.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow")
        {
            return BOOL(1);
        }

        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
        if !topmost {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }

        let mut title_buf = [0u16; 128];
        let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) }.max(0) as usize;
        let title = String::from_utf16_lossy(&title_buf[..title_len]);

        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let Some(exe) = process_image_lower(pid) else {
            return BOOL(1);
        };

        if is_modern_osd_pill(
            &class_name,
            &title,
            &exe,
            topmost,
            (rc.left, rc.top, rc.right, rc.bottom),
            ctx.monitor,
        ) {
            let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
            ctx.hidden += 1;
        }
        BOOL(1)
    }

    let mut ctx = Ctx { monitor, hidden: 0 };
    let ptr = (&mut ctx as *mut Ctx) as isize;
    // SAFETY: `enum_proc` only borrows `ctx` synchronously during `EnumWindows`.
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(ptr)) };
    ctx.hidden
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::ScreenRect;

    fn mon_1080p(scale: f32) -> MonitorMetrics {
        let w = (1920.0 * scale).round() as i32;
        let h = (1080.0 * scale).round() as i32;
        MonitorMetrics {
            screen_rect: ScreenRect::new(0, 0, w, h),
            work_area: ScreenRect::new(0, 0, w, h),
            dpi_scale: scale,
        }
    }

    #[test]
    fn modern_osd_matcher_accepts_win11_volume_pill_and_rejects_other_shell_windows() {
        let mon = mon_1080p(1.0);
        // Native Windows 11 volume/brightness pill centered near bottom of 1920x1080.
        assert!(is_modern_osd_pill(
            "XamlExplorerHostIslandWindow",
            "",
            r"c:\windows\explorer.exe",
            true,
            (840, 960, 1080, 1016),
            mon,
        ));
        assert!(is_modern_osd_pill(
            "Windows.UI.Core.CoreWindow",
            "DesktopWindowXamlSource",
            r"c:\windows\systemapps\microsoftwindows.client.core_cw5n1h2txyewy\shellhost.exe",
            true,
            (840, 960, 1080, 1016),
            mon,
        ));

        // Reject Task Switcher (has title and full-screen dimensions).
        assert!(!is_modern_osd_pill(
            "XamlExplorerHostIslandWindow",
            "Alternância de Tarefas",
            r"c:\windows\explorer.exe",
            true,
            (0, 0, 1920, 1032),
            mon,
        ));
        // Reject Quick Settings (bottom-right corner, too tall).
        assert!(!is_modern_osd_pill(
            "XamlExplorerHostIslandWindow",
            "",
            r"c:\windows\explorer.exe",
            true,
            (1500, 620, 1900, 1020),
            mon,
        ));
        // Reject non-shell app even with matching rect.
        assert!(!is_modern_osd_pill(
            "XamlExplorerHostIslandWindow",
            "",
            r"c:\program files\other\app.exe",
            true,
            (840, 960, 1080, 1016),
            mon,
        ));
        // Works at 200% DPI scaling too.
        let mon2x = mon_1080p(2.0);
        assert!(is_modern_osd_pill(
            "XamlExplorerHostIslandWindow",
            "",
            r"c:\windows\explorer.exe",
            true,
            (1680, 1920, 2160, 2032),
            mon2x,
        ));
    }
}
