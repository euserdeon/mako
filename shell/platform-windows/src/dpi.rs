use shell_core::{MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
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
