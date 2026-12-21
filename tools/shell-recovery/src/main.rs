//! Standalone emergency recovery utility & crash-safe watchdog for Mako Shell (ADR D7).
//!
//! Zero dependencies on any shell crate:
//! - Interactive mode (no args): closes `mako-shell.exe`, restores Windows taskbar(s), work area,
//!   window animations & any Mako default-app overrides (Finder folder handler / Task Manager IFEO),
//!   and relaunches `explorer.exe` if not running.
//! - Default-apps recovery mode (`--restore-default-apps`): restores only Windows File Explorer
//!   (`HKCU\Software\Classes\Folder\shell\open\command`) and Task Manager (`IFEO\taskmgr.exe`)
//!   entries owned by Mako, using `%APPDATA%\MakoShell\defaults-restore.txt` when present.
//! - Kernel-wait watchdog mode (`--watch-pid <PID> [--restore-taskbar] [--restore-taskbar-state N] [--restore-workarea l,t,r,b] [--restore-min-animate 0|1]`):
//!   sleeps at 0.00% CPU in `WaitForSingleObject` on `mako-shell.exe` and instantaneously restores
//!   only the requested system state the moment `mako-shell.exe` exits — even on a forced crash or
//!   Task Manager termination.
//!   `--restore-shadows` turns Windows' window shadows back on (Mako Shell switches them off).
//!   `--restore-desktop-icons` shows Explorer's desktop icons again (`mako-desktop.exe` hides
//!   them while it draws the desktop), unless the user hid them in Explorer itself.
//!   `--restore-taskbar-state N` puts the taskbar's "automatically hide" back (`ABM_SETSTATE`):
//!   Mako switches it on so Explorer reserves no strip. The state Mako saved before changing
//!   it (`%APPDATA%\MakoShell\taskbar-restore.txt`) is put back in interactive mode too.

#[cfg(not(windows))]
fn main() {
    eprintln!("shell-recovery is only supported on Windows.");
}

#[cfg(windows)]
fn main() {
    use std::ffi::c_void;
    use std::process::Command;
    use std::time::Duration;

    use windows::Win32::Foundation::{CloseHandle, COLORREF, HANDLE, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
        RRF_RT_REG_DWORD, RegCloseKey, RegDeleteKeyW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        SetProcessWorkingSetSize, TerminateProcess, WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::{
        ABM_SETSTATE, APPBARDATA, SHAppBarMessage, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ANIMATIONINFO, EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GetPropW, GetWindowRect,
        HWND_MESSAGE, LWA_ALPHA, PostMessageW, RemovePropW, SetLayeredWindowAttributes,
        SetWindowLongPtrW,
        SPI_SETANIMATION, SPI_SETCURSORS, SPI_SETDROPSHADOW, SPI_SETWORKAREA, SPIF_SENDCHANGE, SW_SHOW, SW_SHOWNA,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindow, ShowWindowAsync, SystemParametersInfoW, WM_CLOSE,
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

    struct OwnedRegKey(HKEY);
    impl Drop for OwnedRegKey {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: Owned Win32 registry key returned by `RegOpenKeyExW`.
                let _ = unsafe { RegCloseKey(self.0) };
            }
        }
    }

    fn defaults_backup_path() -> std::path::PathBuf {
        std::env::var_os("APPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("MakoShell")
            .join("defaults-restore.txt")
    }

    fn read_reg_sz(key: HKEY, name: PCWSTR) -> Option<String> {
        let mut byte_len = 0u32;
        let mut reg_type = REG_SZ;
        // SAFETY: Queries size of a `REG_SZ` value on an open handle.
        let status = unsafe {
            RegQueryValueExW(key, name, None, Some(&raw mut reg_type), None, Some(&raw mut byte_len))
        };
        if status.is_err() || reg_type != REG_SZ {
            return None;
        }
        if byte_len == 0 {
            return Some(String::new());
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut read_len = (buf.len() * 2) as u32;
        // SAFETY: Buffer is sized for `read_len` UTF-16 bytes.
        let status = unsafe {
            RegQueryValueExW(
                key,
                name,
                None,
                Some(&raw mut reg_type),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&raw mut read_len),
            )
        };
        if status.is_err() || reg_type != REG_SZ {
            return None;
        }
        let units = (read_len as usize) / 2;
        let slice = &buf[..units.min(buf.len())];
        let trimmed = slice
            .iter()
            .position(|&c| c == 0)
            .map_or(slice, |nul| &slice[..nul]);
        Some(String::from_utf16_lossy(trimmed))
    }

    fn write_reg_sz(key: HKEY, name: PCWSTR, value: &str) {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        // SAFETY: Writes a `REG_SZ` string to an open writable handle.
        let _ = unsafe { RegSetValueExW(key, name, None, REG_SZ, Some(bytes)) };
    }

    fn restore_default_apps() {
        const FOLDER_COMMAND: PCWSTR = w!(r"Software\Classes\Folder\shell\open\command");
        const FOLDER_OPEN: PCWSTR = w!(r"Software\Classes\Folder\shell\open");
        const FOLDER_SHELL: PCWSTR = w!(r"Software\Classes\Folder\shell");
        const FOLDER_ROOT: PCWSTR = w!(r"Software\Classes\Folder");
        const DELEGATE_EXECUTE: PCWSTR = w!("DelegateExecute");
        const TASKMGR_IFEO: PCWSTR =
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe");
        const DEBUGGER: PCWSTR = w!("Debugger");

        let backup_path = defaults_backup_path();
        let backup = std::fs::read_to_string(&backup_path)
            .map(|raw| defaults_restore::Backup::decode(&raw))
            .unwrap_or_default();

        // 1. Restore HKCU folder handler only if it currently points to `mako-finder.exe`.
        let mut raw_folder = HKEY::default();
        // SAFETY: Read-only open of per-user folder command key.
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                FOLDER_COMMAND,
                None,
                KEY_QUERY_VALUE,
                &raw mut raw_folder,
            )
        }
        .is_ok()
        {
            let key = OwnedRegKey(raw_folder);
            let cmd = read_reg_sz(key.0, PCWSTR::null());
            drop(key);
            if cmd
                .as_deref()
                .is_some_and(|c| defaults_restore::command_targets_exe(c, "mako-finder.exe"))
            {
                if backup.folder_had_key == Some(true) {
                    let mut w_raw = HKEY::default();
                    // SAFETY: Opens existing per-user key to restore prior values.
                    if unsafe {
                        RegOpenKeyExW(
                            HKEY_CURRENT_USER,
                            FOLDER_COMMAND,
                            None,
                            KEY_SET_VALUE,
                            &raw mut w_raw,
                        )
                    }
                    .is_ok()
                    {
                        let wkey = OwnedRegKey(w_raw);
                        match &backup.folder_command {
                            Some(prev) => write_reg_sz(wkey.0, PCWSTR::null(), prev),
                            None => {
                                // SAFETY: Deletes default value written by Mako.
                                let _ = unsafe { RegDeleteValueW(wkey.0, PCWSTR::null()) };
                            }
                        }
                        match &backup.folder_delegate {
                            Some(prev) => write_reg_sz(wkey.0, DELEGATE_EXECUTE, prev),
                            None => {
                                // SAFETY: Deletes `DelegateExecute` written by Mako.
                                let _ = unsafe { RegDeleteValueW(wkey.0, DELEGATE_EXECUTE) };
                            }
                        }
                    }
                } else {
                    for subkey in [FOLDER_COMMAND, FOLDER_OPEN, FOLDER_SHELL, FOLDER_ROOT] {
                        // SAFETY: Prunes empty keys created by Mako; fails harmlessly if non-empty.
                        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey) };
                    }
                }
                // SAFETY: Notifies Windows Shell that folder associations changed.
                unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
            }
        }

        // 2. Restore HKLM IFEO `taskmgr.exe` only if `Debugger` currently points to `mako-activity.exe`.
        let mut ifeo_still_active = false;
        let mut raw_ifeo = HKEY::default();
        // SAFETY: Read-only open of IFEO `taskmgr.exe` key (allowed for standard users).
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                TASKMGR_IFEO,
                None,
                KEY_QUERY_VALUE,
                &raw mut raw_ifeo,
            )
        }
        .is_ok()
        {
            let key = OwnedRegKey(raw_ifeo);
            let dbg = read_reg_sz(key.0, DEBUGGER);
            drop(key);
            if dbg
                .as_deref()
                .is_some_and(|c| defaults_restore::command_targets_exe(c, "mako-activity.exe"))
            {
                let mut w_raw = HKEY::default();
                // SAFETY: Attempts writable open of `HKLM` IFEO key (succeeds when elevated).
                if unsafe {
                    RegOpenKeyExW(
                        HKEY_LOCAL_MACHINE,
                        TASKMGR_IFEO,
                        None,
                        KEY_SET_VALUE,
                        &raw mut w_raw,
                    )
                }
                .is_ok()
                {
                    let wkey = OwnedRegKey(w_raw);
                    match &backup.taskmgr_debugger {
                        Some(prev) => write_reg_sz(wkey.0, DEBUGGER, prev),
                        None => {
                            // SAFETY: Removes `Debugger` value written by Mako.
                            let _ = unsafe { RegDeleteValueW(wkey.0, DEBUGGER) };
                            drop(wkey);
                            // SAFETY: Prunes empty `taskmgr.exe` IFEO key.
                            let _ = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, TASKMGR_IFEO) };
                        }
                    }
                } else {
                    ifeo_still_active = true;
                    eprintln!(
                        "Mako recovery: Task Manager override is still set in HKLM; re-run `shell-recovery.exe --restore-default-apps` as Administrator to remove it."
                    );
                }
            }
        }

        if !ifeo_still_active {
            let _ = std::fs::remove_file(backup_path);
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

    fn saved_state_path() -> std::path::PathBuf {
        std::env::var_os("APPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("MakoShell")
            .join("taskbar-restore.txt")
    }

    /// The taskbar state Mako Shell saved before changing it (same format as `taskbar.rs`).
    fn saved_taskbar_state() -> Option<u32> {
        let text = std::fs::read_to_string(saved_state_path()).ok()?;
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "taskbar-state").then(|| value.trim().parse().ok())?
        })
    }

    /// Puts the taskbar's "automatically hide" back and forgets the saved state.
    fn restore_taskbar_state(state: u32) {
        // SAFETY: Read-only lookup of Explorer's taskbar.
        let tray = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.unwrap_or_default();
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: tray,
            lParam: LPARAM(state as isize),
            ..Default::default()
        };
        // SAFETY: `data.cbSize` is set; `lParam` carries the state to put back.
        unsafe {
            SHAppBarMessage(ABM_SETSTATE, &mut data);
        }
        let _ = std::fs::remove_file(saved_state_path());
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

    /// Mako Shell draws the arrow aside while it shows a menu of another app's title bar.
    fn restore_pointers() {
        // SAFETY: Reads the pointers again from the user's settings.
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETCURSORS,
                0,
                None,
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
    }

    /// Shows again the windows of other apps Mako Shell had made clear while one was dragged by its
    /// bar, with the extended style each had, kept with it plus one. The same as `bring_back_all` of
    /// `platform-windows`.
    fn restore_clear_windows() {
        unsafe extern "system" fn each(window: HWND, _: LPARAM) -> BOOL {
            // SAFETY: Reads, and the style kept with the window given back to it.
            unsafe {
                let kept = GetPropW(window, w!("MakoStandInClear")).0 as usize;
                if kept != 0 {
                    let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
                    SetWindowLongPtrW(window, GWL_EXSTYLE, (kept - 1) as isize);
                    let _ = RemovePropW(window, w!("MakoStandInClear"));
                }
            }
            true.into()
        }
        // SAFETY: A callback that only touches the window it is given.
        let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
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

    /// Shows the list of Explorer's desktop icons, which `mako-desktop.exe` hides. Nothing else
    /// about them was changed. The same as `restore_explorer_icons` of `platform-windows`.
    fn restore_desktop_icons() {
        fn child(parent: Option<HWND>, after: Option<HWND>, class: PCWSTR) -> Option<HWND> {
            // SAFETY: Read-only window lookup.
            unsafe { FindWindowExW(parent, after, class, PCWSTR::null()) }
                .ok()
                .filter(|hwnd| !hwnd.is_invalid())
        }
        let mut hidden = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `hidden` and `size` are locals of the size a DWORD needs.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
                w!("HideIcons"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut hidden as *mut u32).cast::<c_void>()),
                Some(&mut size),
            )
        };
        if read.is_ok() && hidden != 0 {
            return;
        }
        let view_of = |parent| child(Some(parent), None, w!("SHELLDLL_DefView"));
        let mut view = child(None, None, w!("Progman")).and_then(view_of);
        let mut worker = None;
        for _ in 0..64 {
            if view.is_some() {
                break;
            }
            worker = child(None, worker, w!("WorkerW"));
            let Some(worker) = worker else {
                break;
            };
            view = view_of(worker);
        }
        if let Some(list) = view.and_then(|view| child(Some(view), None, w!("SysListView32"))) {
            // SAFETY: Shows a window of Explorer's without waiting for it.
            let _ = unsafe { ShowWindowAsync(list, SW_SHOWNA) };
        }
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
    let mut restore_icons = false;
    let mut restore_min_animate_val: Option<i32> = None;
    let mut taskbar_state: Option<u32> = None;
    let mut restore_defaults_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--watch-pid" => {
                watch_pid = args.next().and_then(|v| v.parse::<u32>().ok());
            }
            "--restore-shadows" => restore_shadows = true,
            "--restore-desktop-icons" => restore_icons = true,
            "--restore-default-apps" => restore_defaults_only = true,
            "--restore-taskbar" => {
                restore_taskbar_flag = true;
            }
            "--restore-taskbar-state" => {
                taskbar_state = args.next().and_then(|v| v.parse::<u32>().ok());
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
        restore_pointers();
        restore_clear_windows();
        if let Some(state) = taskbar_state {
            restore_taskbar_state(state);
        }
        if restore_taskbar_flag {
            show_all_taskbars();
        }
        if !workarea_rects.is_empty() {
            restore_work_areas(&workarea_rects);
        }
        if let Some(min_anim) = restore_min_animate_val {
            restore_min_animate(min_anim);
        }
        if restore_shadows {
            restore_window_shadows();
        }
        if restore_icons {
            restore_desktop_icons();
        }
        if restore_defaults_only {
            restore_default_apps();
        }
        return;
    }

    if restore_defaults_only {
        restore_default_apps();
        println!("Mako Shell recovery: Windows default-app overrides restored.");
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

    // 2. Terminate any remaining `mako-shell.exe`, `mako-decorator.exe` or `mako-desktop.exe`.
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
    let mut others = find_pids_by_name("mako-decorator.exe");
    others.extend(find_pids_by_name("mako-desktop.exe"));
    for pid in &others {
        if let Ok(proc_h) = unsafe { OpenProcess(PROCESS_TERMINATE, false, *pid) } {
            let proc_h = OwnedHandle(proc_h);
            let _ = unsafe { TerminateProcess(proc_h.0, 0) };
        }
    }

    // 3. Ensure all Windows taskbar windows, desktop work area & window animations are restored.
    if let Some(state) = taskbar_state.or_else(saved_taskbar_state) {
        restore_taskbar_state(state);
    }
    show_all_taskbars();
    restore_work_areas(&workarea_rects);
    restore_window_shadows();
    restore_min_animate(restore_min_animate_val.unwrap_or(1));
    restore_desktop_icons();
    restore_default_apps();

    // 4. Relaunch `explorer.exe` if it is not currently running.
    let explorer_pids = find_pids_by_name("explorer.exe");
    if explorer_pids.is_empty() {
        let _ = Command::new(r"C:\Windows\explorer.exe").spawn();
        println!("Mako Shell recovery: relaunched explorer.exe.");
    }

    println!(
        "Mako Shell recovery complete (terminated {} leftover mako-shell process(es), taskbar, work area, animations & default apps restored).",
        remaining.len()
    );
}

#[cfg(windows)]
mod defaults_restore {
    use std::path::Path;

    #[derive(Debug, Default, PartialEq, Eq)]
    pub(super) struct Backup {
        pub(super) folder_had_key: Option<bool>,
        pub(super) folder_command: Option<String>,
        pub(super) folder_delegate: Option<String>,
        pub(super) taskmgr_debugger: Option<String>,
    }

    impl Backup {
        pub(super) fn decode(raw: &str) -> Self {
            let mut out = Self::default();
            for line in raw.lines() {
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                match key.trim() {
                    "folder-had-key" => out.folder_had_key = Some(value.trim() == "1"),
                    "folder-command" => out.folder_command = Some(value.to_string()),
                    "folder-delegate" => out.folder_delegate = Some(value.to_string()),
                    "taskmgr-debugger" => out.taskmgr_debugger = Some(value.to_string()),
                    _ => {}
                }
            }
            out
        }
    }

    pub(super) fn command_targets_exe(command: &str, expected_file_name: &str) -> bool {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return false;
        }
        let exe_token = if let Some(rest) = trimmed.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else {
            trimmed.split_whitespace().next().unwrap_or("")
        };
        Path::new(exe_token)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(expected_file_name))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_defaults_restore_backup_and_matches_mako_executables() {
            let parsed = Backup::decode(
                "folder-had-key=1\nfolder-command=\"C:\\Apps\\Files.exe\" \"%1\"\nfolder-delegate=\ntaskmgr-debugger=\"C:\\Tools\\procexp64.exe\"\n",
            );
            assert_eq!(parsed.folder_had_key, Some(true));
            assert_eq!(
                parsed.folder_command.as_deref(),
                Some(r#""C:\Apps\Files.exe" "%1""#)
            );
            assert_eq!(parsed.folder_delegate.as_deref(), Some(""));
            assert_eq!(
                parsed.taskmgr_debugger.as_deref(),
                Some(r#""C:\Tools\procexp64.exe""#)
            );

            assert!(command_targets_exe(
                r#""C:\Program Files\Mako\mako-finder.exe" "%1""#,
                "mako-finder.exe"
            ));
            assert!(command_targets_exe(
                r#""C:\Program Files\Mako\MAKO-ACTIVITY.EXE""#,
                "mako-activity.exe"
            ));
            assert!(!command_targets_exe(
                r#""C:\Sysinternals\procexp64.exe""#,
                "mako-activity.exe"
            ));
        }
    }
}
