//! Standalone emergency recovery utility & crash-safe watchdog for Mako Shell (ADR D7).
//!
//! Zero dependencies on any shell crate:
//! - Interactive mode (no args): closes `mako-shell.exe`, restores Windows taskbar(s), work area &
//!   window animations, and relaunches `explorer.exe` if not running.
//! - Kernel-wait watchdog mode (`--watch-pid <PID> [--restore-taskbar] [--restore-workarea l,t,r,b] [--restore-min-animate 0|1]`):
//!   sleeps at 0.00% CPU in `WaitForSingleObject` on `mako-shell.exe` and instantaneously restores
//!   only the requested system state the moment `mako-shell.exe` exits — even on a forced crash or
//!   Task Manager termination.
//!   `--restore-shadows` turns Windows' window shadows back on (Mako Shell switches them off).

#[cfg(not(windows))]
fn main() {
    eprintln!("shell-recovery is only supported on Windows.");
}

#[cfg(windows)]
fn main() {
    use std::ffi::c_void;
    use std::process::Command;
    use std::time::Duration;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        SetProcessWorkingSetSize, TerminateProcess, WaitForSingleObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ANIMATIONINFO, EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GWL_STYLE,
        GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE,
        IsIconic, IsWindowVisible, IsZoomed, PostMessageW, SPI_SETANIMATION, SPI_SETDROPSHADOW,
        SPI_SETWORKAREA, SPIF_SENDCHANGE, SW_SHOW, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, SystemParametersInfoW, WM_CLOSE,
        WS_CAPTION, WS_EX_TOOLWINDOW, WS_THICKFRAME,
    };
    use windows::core::{BOOL, PCWSTR, w};

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: Owned Win32 handle returned by snapshot or `OpenProcess`.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn show_all_taskbars() {
        // SAFETY: Shows primary Windows taskbar window if hidden.
        if let Ok(hwnd) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
            && !hwnd.is_invalid()
        {
            // SAFETY: Restores taskbar visibility.
            let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        }

        let mut prev = HWND::default();
        for _ in 0..16 {
            // SAFETY: Enumerates all secondary monitor taskbars.
            let Ok(next) = (unsafe {
                FindWindowExW(
                    None,
                    Some(prev),
                    w!("Shell_SecondaryTrayWnd"),
                    PCWSTR::null(),
                )
            }) else {
                break;
            };
            if next.is_invalid() {
                break;
            }
            // SAFETY: Shows secondary taskbar window.
            let _ = unsafe { ShowWindow(next, SW_SHOW) };
            prev = next;
        }
    }

    fn restore_work_areas(explicit_rects: &[RECT]) {
        if !explicit_rects.is_empty() {
            for &rect in explicit_rects {
                let mut rc = rect;
                // SAFETY: `rc` is a valid `RECT` matching `SPI_SETWORKAREA`.
                let _ = unsafe {
                    SystemParametersInfoW(
                        SPI_SETWORKAREA,
                        0,
                        Some((&mut rc as *mut RECT).cast::<c_void>()),
                        SPIF_SENDCHANGE,
                    )
                };
            }
            return;
        }

        // Derive normal primary work area from `Shell_TrayWnd` rect if explicit rects weren't passed.
        let Ok(tray) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }) else {
            return;
        };
        if tray.is_invalid() {
            return;
        }
        let mut tray_rc = RECT::default();
        // SAFETY: Valid `RECT` pointer.
        if unsafe { GetWindowRect(tray, &mut tray_rc) }.is_err() {
            return;
        }
        let tray_w = tray_rc.right - tray_rc.left;
        let tray_h = tray_rc.bottom - tray_rc.top;
        if tray_w <= 0 || tray_h <= 0 || tray_rc.top <= 0 {
            return;
        }
        let mut rc = RECT {
            left: tray_rc.left,
            top: 0,
            right: tray_rc.right,
            bottom: tray_rc.top,
        };
        // SAFETY: `rc` is a valid `RECT` pointer matching `SPI_SETWORKAREA`.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some((&mut rc as *mut RECT).cast::<c_void>()),
                SPIF_SENDCHANGE,
            )
        };
    }

    unsafe extern "system" fn reflow_maximized_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let self_pid = lparam.0 as u32;
        // SAFETY: Read-only Win32 window queries + async `SetWindowPos` on eligible maximized windows.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || !IsZoomed(hwnd).as_bool()
            {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == self_pid {
                return BOOL(1);
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return BOOL(1);
            }
            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf).max(0) as usize;
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
                    | "EdgeUiInputTopWndClass"
                    | "ApplicationManager_ImmersiveShellWindow"
            ) {
                return BOOL(1);
            }
            let mut win_rc = RECT::default();
            if GetWindowRect(hwnd, &mut win_rc).is_err() {
                return BOOL(1);
            }
            if (win_rc.right - win_rc.left) < 120 || (win_rc.bottom - win_rc.top) < 80 {
                return BOOL(1);
            }
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
                return BOOL(1);
            }
            let sr = mi.rcMonitor;
            let wa = mi.rcWork;
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
            let has_frame = (style & WS_THICKFRAME.0) != 0;
            let covers_screen = win_rc.left <= sr.left + 2
                && win_rc.top <= sr.top + 2
                && win_rc.right >= sr.right - 2
                && win_rc.bottom >= sr.bottom - 2;
            if covers_screen && (!has_caption || !has_frame) {
                return BOOL(1);
            }
            let mut ext_rc = win_rc;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut ext_rc as *mut RECT).cast::<c_void>(),
                std::mem::size_of::<RECT>() as u32,
            );
            let aligned = (ext_rc.left - wa.left).abs() <= 2
                && (ext_rc.top - wa.top).abs() <= 2
                && (ext_rc.right - wa.right).abs() <= 2
                && (ext_rc.bottom - wa.bottom).abs() <= 2;
            if aligned {
                return BOOL(1);
            }
            let left_inset = (ext_rc.left - win_rc.left).clamp(0, 24);
            let top_inset = (ext_rc.top - win_rc.top).clamp(0, 24);
            let right_inset = (win_rc.right - ext_rc.right).clamp(0, 24);
            let bottom_inset = (win_rc.bottom - ext_rc.bottom).clamp(0, 24);
            let _ = SetWindowPos(
                hwnd,
                None,
                wa.left - left_inset,
                wa.top - top_inset,
                (wa.right - wa.left) + left_inset + right_inset,
                (wa.bottom - wa.top) + top_inset + bottom_inset,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            );
        }
        BOOL(1)
    }

    fn reflow_maximized_windows_to_live_workareas() {
        let self_pid = std::process::id() as isize;
        // SAFETY: Synchronous top-level window enumeration using a scalar PID in `lparam`.
        unsafe {
            let _ = EnumWindows(Some(reflow_maximized_enum_proc), LPARAM(self_pid));
        }
    }

    /// Turns Windows' window shadows back on for this session (Mako Shell turns them off).
    fn restore_window_shadows() {
        // SAFETY: `SPI_SETDROPSHADOW` takes the BOOL itself in `pvParam`; nothing is read.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_SETDROPSHADOW,
                0,
                Some(std::ptr::without_provenance_mut::<c_void>(1)),
                SPIF_SENDCHANGE,
            )
        };
    }

    fn restore_min_animate(min_animate: i32) {
        let mut info = ANIMATIONINFO {
            cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: min_animate,
        };
        // SAFETY: `info` is initialized with its exact `cbSize` for `SPI_SETANIMATION`.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_SETANIMATION,
                info.cbSize,
                Some((&mut info as *mut ANIMATIONINFO).cast::<c_void>()),
                SPIF_SENDCHANGE,
            )
        };
    }

    fn parse_rects(s: &str) -> Vec<RECT> {
        s.split(';')
            .filter_map(|chunk| {
                let parts: Vec<i32> = chunk
                    .split(',')
                    .filter_map(|p| p.trim().parse().ok())
                    .collect();
                if parts.len() == 4 {
                    Some(RECT {
                        left: parts[0],
                        top: parts[1],
                        right: parts[2],
                        bottom: parts[3],
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    let mut watch_pid: Option<u32> = None;
    let mut restore_taskbar_flag = false;
    let mut workarea_rects: Vec<RECT> = Vec::new();
    let mut restore_shadows = false;
    let mut restore_min_animate_val: Option<i32> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--watch-pid" => {
                watch_pid = args.next().and_then(|v| v.parse::<u32>().ok());
            }
            "--restore-shadows" => restore_shadows = true,
            "--restore-taskbar" => {
                restore_taskbar_flag = true;
            }
            "--restore-workarea" => {
                if let Some(v) = args.next() {
                    workarea_rects = parse_rects(&v);
                }
            }
            "--restore-min-animate" => {
                restore_min_animate_val = args.next().and_then(|v| v.parse::<i32>().ok());
            }
            _ => {}
        }
    }

    // Kernel-wait crash failsafe mode (0% CPU & minimal RAM until `mako-shell.exe` terminates).
    // Every restoration action is strictly opt-in so taskbar/workarea are never modified when
    // `replace_taskbar == false`, and a user's `iMinAnimate == 0` preference is never clobbered.
    if let Some(pid) = watch_pid {
        // SAFETY: Trims unused startup pages before blocking in `WaitForSingleObject`.
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
        // SAFETY: Read-only synchronization handle to wait on process exit.
        if let Ok(proc_h) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            let proc_h = OwnedHandle(proc_h);
            // SAFETY: Blocks in kernel until watched process exits.
            unsafe {
                WaitForSingleObject(proc_h.0, INFINITE);
            }
        }
        if restore_taskbar_flag {
            show_all_taskbars();
        }
        if !workarea_rects.is_empty() {
            restore_work_areas(&workarea_rects);
            reflow_maximized_windows_to_live_workareas();
        }
        if let Some(min_anim) = restore_min_animate_val {
            restore_min_animate(min_anim);
        }
        if restore_shadows {
            restore_window_shadows();
        }
        return;
    }

    fn find_pids_by_name(target_lower: &str) -> Vec<u32> {
        // SAFETY: Takes a read-only process list snapshot.
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return Vec::new();
        };
        let snap = OwnedHandle(snap);

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut pids = Vec::new();
        // SAFETY: `entry.dwSize` matches `PROCESSENTRY32W`.
        if unsafe { Process32FirstW(snap.0, &mut entry) }.is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if name == target_lower {
                    pids.push(entry.th32ProcessID);
                }
                // SAFETY: Iterates next process in the valid snapshot.
                if unsafe { Process32NextW(snap.0, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        pids
    }

    // 1. Ask `MakoShellDockWindow` and optional `MakoDecoratorHostWindow` to close gracefully first.
    // SAFETY: Read-only window lookup and async `WM_CLOSE` post.
    if let Ok(dock_hwnd) = unsafe { FindWindowW(w!("MakoShellDockWindow"), PCWSTR::null()) }
        && !dock_hwnd.is_invalid()
    {
        // SAFETY: Posts standard `WM_CLOSE` to our shell window.
        let _ = unsafe { PostMessageW(Some(dock_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        std::thread::sleep(Duration::from_millis(250));
    }
    if let Ok(dec_hwnd) = unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            w!("MakoDecoratorHostWindow"),
            PCWSTR::null(),
        )
    } && !dec_hwnd.is_invalid()
    {
        let _ = unsafe { PostMessageW(Some(dec_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        std::thread::sleep(Duration::from_millis(250));
    }

    // 2. Terminate any remaining `mako-shell.exe` or `mako-decorator.exe` processes.
    // (Terminating `mako-decorator.exe` triggers the DLL's host-exit watchdog to auto-detach!)
    let remaining = find_pids_by_name("mako-shell.exe");
    for pid in &remaining {
        // SAFETY: Terminates hung `mako-shell.exe` instance during emergency recovery.
        if let Ok(proc_h) = unsafe { OpenProcess(PROCESS_TERMINATE, false, *pid) } {
            let proc_h = OwnedHandle(proc_h);
            // SAFETY: Valid process handle with `PROCESS_TERMINATE` right.
            let _ = unsafe { TerminateProcess(proc_h.0, 0) };
        }
    }
    let remaining_dec = find_pids_by_name("mako-decorator.exe");
    for pid in &remaining_dec {
        if let Ok(proc_h) = unsafe { OpenProcess(PROCESS_TERMINATE, false, *pid) } {
            let proc_h = OwnedHandle(proc_h);
            let _ = unsafe { TerminateProcess(proc_h.0, 0) };
        }
    }

    // 3. Ensure all Windows taskbar windows, desktop work area & window animations are restored.
    show_all_taskbars();
    restore_work_areas(&workarea_rects);
    reflow_maximized_windows_to_live_workareas();
    restore_window_shadows();
    restore_min_animate(restore_min_animate_val.unwrap_or(1));

    // 4. Relaunch `explorer.exe` if it is not currently running.
    let explorer_pids = find_pids_by_name("explorer.exe");
    if explorer_pids.is_empty() {
        let _ = Command::new(r"C:\Windows\explorer.exe").spawn();
        println!("Mako Shell recovery: relaunched explorer.exe.");
    }

    println!(
        "Mako Shell recovery complete (terminated {} leftover mako-shell process(es), taskbar, work area & animations restored).",
        remaining.len()
    );
}
