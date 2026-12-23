//! Plain reads about other top-level windows: what they are, where they are, whether they show.

use std::ffi::c_void;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME, WS_EX_TRANSPARENT,
};

pub(crate) fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

pub(crate) fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: `buf` is a valid output buffer.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

pub(crate) fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid output pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// One of Mako's own windows (the Dock, a menu, the Finder in this process).
pub(crate) fn is_own_window(hwnd: HWND) -> bool {
    // SAFETY: Plain read.
    window_pid(hwnd) == unsafe { GetCurrentProcessId() }
}

pub(crate) fn window_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut rc = RECT::default();
    // SAFETY: `rc` is a valid output pointer.
    unsafe { GetWindowRect(hwnd, &mut rc) }.ok()?;
    Some(ScreenRect::new(
        rc.left,
        rc.top,
        rc.right - rc.left,
        rc.bottom - rc.top,
    ))
}

/// The visible frame (without the invisible resize borders).
pub(crate) fn frame_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut rc = RECT::default();
    // SAFETY: `rc` is exactly the attribute's size.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rc as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    Some(ScreenRect::new(
        rc.left,
        rc.top,
        rc.right - rc.left,
        rc.bottom - rc.top,
    ))
}

/// Hidden by DWM: on another virtual desktop, or a suspended Store app.
pub(crate) fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is exactly the attribute's size.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

/// The windows that show, front to back, but for those `leave_out` names by handle and place, and
/// for those a pixel large, which nobody sees (the hosts of the captures, that come and go).
pub(crate) fn shown_front_to_back(leave_out: impl FnMut(isize, ScreenRect) -> bool) -> Vec<isize> {
    shown_with_places(leave_out)
        .into_iter()
        .map(|(raw, _)| raw)
        .collect()
}

/// The same, each with its place.
pub(crate) fn shown_with_places(
    mut leave_out: impl FnMut(isize, ScreenRect) -> bool,
) -> Vec<(isize, ScreenRect)> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: `data` is the `Vec` owned by the caller for the whole enumeration.
        let found = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        // SAFETY: Plain reads.
        if unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() } {
            found.push(hwnd);
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::with_capacity(64);
    // SAFETY: The callback only writes into `found`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) };
    found
        .into_iter()
        .filter_map(|hwnd| {
            let (raw, place) = (hwnd.0 as isize, window_rect(hwnd)?);
            let shows = place.width > 1
                && place.height > 1
                && !leave_out(raw, place)
                && !is_cloaked(hwnd);
            shows.then_some((raw, place))
        })
        .collect()
}

/// Whether the window lets the pointer through, or never takes the keyboard: what floats over the
/// apps, and is none itself.
pub(crate) fn floats_over_apps(raw: isize) -> bool {
    // SAFETY: Plain read, 0 for a window already gone.
    let ex = unsafe { GetWindowLongW(HWND(raw as *mut std::ffi::c_void), GWL_EXSTYLE) } as u32;
    ex & (WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0) != 0
}

/// A window the user thinks of as an app window: visible, top-level, unowned, not a tool
/// window, with a caption or a resizable frame (borderless Electron apps).
pub(crate) fn is_app_window(hwnd: HWND) -> bool {
    // SAFETY: Plain reads.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        if GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null()) {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_CHILD.0 != 0 || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
            return false;
        }
        let captioned = style & WS_CAPTION.0 == WS_CAPTION.0;
        let resizable_popup = style & WS_POPUP.0 != 0 && style & WS_THICKFRAME.0 != 0;
        captioned || resizable_popup
    }
}

pub(crate) fn alive(hwnd: HWND) -> bool {
    // SAFETY: Plain read.
    unsafe { IsWindow(Some(hwnd)).as_bool() }
}
