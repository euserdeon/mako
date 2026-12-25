use shell_core::{Language, MonitorMetrics, ScreenRect, WindowId};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Globalization::{GetLocaleInfoEx, GetUserDefaultLocaleName, LOCALE_SSHORTTIME};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
    MonitorFromRect, MonitorFromWindow,
};
use windows::core::PCWSTR;
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::SystemServices::{
    HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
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

/// Has Windows take back what this process freed and its heaps still keep for later: after much was
/// made and let go of once, and never again. It takes a moment; not for a thread that draws.
pub(crate) fn give_back_freed_memory() {
    let how = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: Documented for all the heaps of a process at once, with no heap named; `how` is read
    // within the call.
    unsafe {
        let how = Some(std::ptr::from_ref(&how).cast());
        let _ = HeapSetInformation(None, HeapOptimizeResources, how, size_of::<HEAP_OPTIMIZE_RESOURCES_INFORMATION>());
    }
}

/// Enables Per-Monitor v2 DPI awareness so window coordinates and icons are razor-sharp.
pub fn enable_per_monitor_v2() {
    // SAFETY: Process-wide DPI awareness setup; safe to call once before window creation.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Queries physical screen rect, work area, and effective DPI scale of the primary monitor.
pub fn primary_monitor_metrics() -> MonitorMetrics {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` always returns a valid HMONITOR.
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    metrics_of(hmon)
}

/// Metrics of the monitor that most of `rect` is on, or the nearest one.
pub(crate) fn monitor_metrics_at(rect: ScreenRect) -> MonitorMetrics {
    let rect = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    // SAFETY: A pure query; `MONITOR_DEFAULTTONEAREST` always returns a valid HMONITOR.
    metrics_of(unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) })
}

/// Metrics of the monitor the pointer is on, where a new window belongs: the main one if there
/// is no telling.
pub(crate) fn pointer_monitor_metrics() -> MonitorMetrics {
    let mut at = POINT::default();
    // SAFETY: Read-only query into a stack local.
    match unsafe { GetCursorPos(&mut at) } {
        Ok(()) => monitor_metrics_at(ScreenRect::new(at.x, at.y, 1, 1)),
        Err(_) => primary_monitor_metrics(),
    }
}

/// Metrics of the monitor a new window belongs on: that of the window it was asked for in, or the
/// pointer's where none is told.
pub(crate) fn monitor_metrics_near(asked_in: Option<ScreenRect>) -> MonitorMetrics {
    asked_in.map_or_else(pointer_monitor_metrics, monitor_metrics_at)
}

/// Where a window of `width` by `height` (in DIPs) that `over` asked for opens: over the middle of it,
/// or in the middle of the monitor the pointer is on. Whole on its monitor either way.
pub fn dialog_rect(over: Option<ScreenRect>, width: i32, height: i32) -> ScreenRect {
    dialog_rect_on(monitor_metrics_near(over), over, width, height)
}

fn dialog_rect_on(monitor: MonitorMetrics, over: Option<ScreenRect>, width: i32, height: i32) -> ScreenRect {
    let work = monitor.work_area;
    let size = |dips: i32, room: i32| ((dips as f32 * monitor.dpi_scale).round() as i32).min(room);
    let (width, height) = (size(width, work.width), size(height, work.height));
    let around = over.unwrap_or(work);
    let middle = |start: i32, length: i32, own: i32| start + (length - own) / 2;
    ScreenRect::new(
        middle(around.x, around.width, width).clamp(work.x, work.right() - width),
        middle(around.y, around.height, height).clamp(work.y, work.bottom() - height),
        width,
        height,
    )
}

/// One display: its device name (`\\.\DISPLAY2`, what a Dock on it is known by), whether it
/// is the main one, and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub device: String,
    pub primary: bool,
    pub metrics: MonitorMetrics,
}

fn display_info(hmon: HMONITOR) -> Option<DisplayInfo> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is a `MONITORINFOEXW` with its size set, as `GetMonitorInfoW` allows.
    let ok = unsafe {
        GetMonitorInfoW(
            hmon,
            (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>(),
        )
    };
    if !ok.as_bool() {
        return None;
    }
    let len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    Some(DisplayInfo {
        device: String::from_utf16_lossy(&info.szDevice[..len]),
        primary: info.monitorInfo.dwFlags & 1 != 0,
        metrics: metrics_of(hmon),
    })
}

/// Every display, the main one included.
pub fn displays() -> Vec<DisplayInfo> {
    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _dc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        // SAFETY: `data` is the vector below, alive for the whole enumeration.
        let found = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        found.push(monitor);
        true.into()
    }
    let mut found: Vec<HMONITOR> = Vec::new();
    // SAFETY: The callback only pushes into `found`, which outlives the call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(visit),
            LPARAM(&mut found as *mut _ as isize),
        )
    };
    found.into_iter().filter_map(display_info).collect()
}

/// The display called `device`, read now (`None` once it is gone).
pub fn display_metrics(device: &str) -> Option<MonitorMetrics> {
    displays()
        .into_iter()
        .find(|display| display.device == device)
        .map(|display| display.metrics)
}

/// The display a window is on: where most of it is, or where a minimized one comes back.
pub fn display_rect_of_window(window: WindowId) -> Option<ScreenRect> {
    let hwnd = HWND(window.0 as isize as *mut std::ffi::c_void);
    // SAFETY: Plain lookup; a window that is gone gives no display.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if hmon.is_invalid() {
        return None;
    }
    Some(metrics_of(hmon).screen_rect)
}

fn metrics_of(hmon: HMONITOR) -> MonitorMetrics {
    query_monitor_entry(hmon)
        .map(|entry| entry.metrics)
        .unwrap_or_default()
}

pub(crate) fn query_monitor_entry(hmon: HMONITOR) -> Option<MonitorEntry> {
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

/// Whether the displays themselves changed between two readings: one came or went, or changed
/// place, size or scale. Their work areas do not count, as Mako's own bars change those.
pub fn displays_changed(before: &[MonitorEntry], now: &[MonitorEntry]) -> bool {
    before.len() != now.len()
        || before.iter().zip(now).any(|(a, b)| {
            (a.hmon_raw, a.is_primary, a.metrics.screen_rect)
                != (b.hmon_raw, b.is_primary, b.metrics.screen_rect)
                || (a.metrics.dpi_scale - b.metrics.dpi_scale).abs() > 1e-3
        })
}

/// The one of `monitors` at this place on screen, if any.
pub fn monitor_at(monitors: &[MonitorEntry], x: i32, y: i32) -> Option<MonitorEntry> {
    monitors
        .iter()
        .find(|monitor| monitor.metrics.screen_rect.contains(x, y))
        .copied()
}

/// The one of `monitors` the pointer is on, if there is telling.
pub fn pointer_monitor(monitors: &[MonitorEntry]) -> Option<MonitorEntry> {
    let mut at = POINT::default();
    // SAFETY: Read-only query into a stack local.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    monitor_at(monitors, at.x, at.y)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_opens_over_the_window_that_asked_for_it_and_whole_on_its_monitor() {
        let at_125 = monitor(1, ScreenRect::new(-1366, 0, 1366, 768), 1.25).metrics;
        let work = at_125.work_area;
        let over = ScreenRect::new(-1100, 100, 900, 600);
        let rect = dialog_rect_on(at_125, Some(over), 600, 400);
        assert_eq!((rect.width, rect.height), (750, 500));
        assert_eq!((rect.x, rect.y), (-1025, 150));

        // One half out of the screen does not take the dialog with it.
        let half_out = ScreenRect::new(-1700, -300, 900, 600);
        let rect = dialog_rect_on(at_125, Some(half_out), 600, 400);
        assert_eq!((rect.x, rect.y), (work.x, work.y));

        // Nobody's window: the middle. And never larger than the monitor.
        let rect = dialog_rect_on(at_125, None, 4000, 4000);
        assert_eq!(rect, work);
    }

    fn monitor(hmon_raw: isize, screen: ScreenRect, dpi_scale: f32) -> MonitorEntry {
        MonitorEntry {
            metrics: MonitorMetrics {
                screen_rect: screen,
                work_area: screen,
                dpi_scale,
            },
            is_primary: hmon_raw == 1,
            hmon_raw,
        }
    }

    fn two() -> Vec<MonitorEntry> {
        vec![
            monitor(1, ScreenRect::new(0, 0, 1920, 1080), 1.0),
            monitor(2, ScreenRect::new(-1920, 94, 1920, 1080), 1.0),
        ]
    }

    #[test]
    fn a_change_on_any_display_counts_but_not_its_work_area() {
        assert!(!displays_changed(&two(), &two()));

        let mut now = two();
        now[1].metrics.work_area.y += 28;
        assert!(!displays_changed(&two(), &now), "a bar reserved its strip");

        let mut now = two();
        now[1].metrics.screen_rect.width = 2560;
        assert!(displays_changed(&two(), &now), "the second one's size");

        let mut now = two();
        now[1].metrics.dpi_scale = 1.5;
        assert!(displays_changed(&two(), &now), "the second one's scale");

        assert!(displays_changed(&two(), &two()[..1]), "one went");
        assert!(displays_changed(&two()[..1], &two()), "one came");
    }

    #[test]
    fn the_monitor_at_a_point_is_the_one_it_is_on() {
        let on = |x, y| monitor_at(&two(), x, y).map(|monitor| monitor.hmon_raw);
        assert_eq!(on(10, 10), Some(1));
        assert_eq!(on(-5, 500), Some(2));
        assert_eq!(on(-5, 10), None, "above the second one");
    }
}
