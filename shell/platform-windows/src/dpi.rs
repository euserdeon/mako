use shell_core::{Language, MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Globalization::{GetLocaleInfoEx, GetUserDefaultLocaleName, LOCALE_SSHORTTIME};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::core::BOOL;

const MONITORINFOF_PRIMARY: u32 = 1;

/// Full per-monitor descriptor returned by `all_monitors_metrics()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorEntry {
    pub metrics: MonitorMetrics,
    pub is_primary: bool,
    pub hmon_raw: isize,
}

/// Advises Windows to release unused initialization pages from the process working set.
pub fn trim_process_working_set() {
    // SAFETY: Passing `usize::MAX` for both min and max is the documented Win32 way to trim
    // the current process working set without imposing hard limits.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Enables Per-Monitor v2 DPI awareness so window coordinates and icons are razor-sharp.
pub fn enable_per_monitor_v2() {
    // SAFETY: Process-wide DPI awareness setup; safe to call once before window creation.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn query_monitor_entry(hmon: HMONITOR) -> Option<MonitorEntry> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to the exact struct size.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    if !ok {
        return None;
    }

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    // SAFETY: `hmon` is valid and output pointers are valid stack locals.
    let dpi_scale = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x >= 48
    {
        dpi_x as f32 / 96.0
    } else {
        1.0
    };

    let rc = info.rcMonitor;
    let wa = info.rcWork;
    Some(MonitorEntry {
        metrics: MonitorMetrics {
            screen_rect: ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top),
            work_area: ScreenRect::new(wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top),
            dpi_scale,
        },
        is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
        hmon_raw: hmon.0 as isize,
    })
}

/// Queries physical screen rect, work area, and effective DPI scale of the primary monitor.
pub fn primary_monitor_metrics() -> MonitorMetrics {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` always returns a valid HMONITOR.
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    query_monitor_entry(hmon)
        .map(|e| e.metrics)
        .unwrap_or_default()
}

/// Enumerates all active display monitors with per-monitor geometry, work area, and DPI scale.
/// The primary monitor is always ordered first.
pub fn all_monitors_metrics() -> Vec<MonitorEntry> {
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data.0` points to the live `Vec<MonitorEntry>` stack local in `all_monitors_metrics`.
        let list = unsafe { &mut *(data.0 as *mut Vec<MonitorEntry>) };
        if let Some(entry) = query_monitor_entry(hmon) {
            list.push(entry);
        }
        BOOL(1)
    }

    let mut monitors: Vec<MonitorEntry> = Vec::with_capacity(4);
    // SAFETY: `monitors` stays pinned on the stack for the synchronous duration of `EnumDisplayMonitors`.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM((&mut monitors as *mut Vec<MonitorEntry>) as isize),
        )
    };
    if monitors.is_empty() {
        monitors.push(MonitorEntry {
            metrics: primary_monitor_metrics(),
            is_primary: true,
            hmon_raw: 0,
        });
    } else {
        monitors.sort_by_key(|m| (!m.is_primary, m.metrics.screen_rect.x, m.metrics.screen_rect.y));
    }
    monitors
}

/// Detects the current Windows user UI language (`pt-BR` vs `en-US`).
pub fn system_ui_language() -> Language {
    let mut buf = [0u16; 85];
    // SAFETY: Valid fixed-size UTF-16 buffer for `GetUserDefaultLocaleName`.
    let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if len > 1 {
        let tag = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
        Language::from_locale_tag(&tag)
    } else {
        Language::EnUs
    }
}

/// Detects whether Windows regional preferences use 24-hour clock format (`H` in short time format).
pub fn system_prefers_24h_clock() -> bool {
    let mut buf = [0u16; 64];
    // SAFETY: Valid stack buffer for `LOCALE_SSHORTTIME`; NULL locale name queries user default.
    let len = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SSHORTTIME, Some(&mut buf)) };
    if len > 1 {
        let fmt = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
        fmt.contains('H')
    } else {
        true
    }
}
