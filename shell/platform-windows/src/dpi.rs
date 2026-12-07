use shell_core::{MonitorMetrics, ScreenRect, WindowId};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};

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

/// Queries physical screen rect, work area, and effective DPI scale of the primary monitor.
pub fn primary_monitor_metrics() -> MonitorMetrics {
    // SAFETY: `MonitorFromPoint` with `MONITOR_DEFAULTTOPRIMARY` always returns a valid HMONITOR.
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    metrics_of(hmon)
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
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to the exact struct size.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool();
    if !ok {
        return MonitorMetrics::default();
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
    MonitorMetrics {
        screen_rect: ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top),
        work_area: ScreenRect::new(wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top),
        dpi_scale,
    }
}
