#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Optional, isolated third-party Win32 titlebar decorator host (`mako-decorator.exe`).
//!
//! Disabled by default (`decorator.json` -> `enabled: false`). When enabled:
//! 1. Observes top-level windows strictly out-of-context (`SetWinEventHook`, ~0% idle CPU).
//! 2. Evaluates the 7-layer read-only external safety gate (`decorator-policy`) BEFORE ever
//!    interacting with a process — skipping games, anti-cheats, launchers, fullscreen, PPL,
//!    elevated processes, UWP/AppContainer, WOW64 mismatch, and custom-chrome apps.
//! 3. Uses targeted per-thread `SetWindowsHookExW(WH_CALLWNDPROC, ..., target_tid)` ONLY on
//!    approved windows and unhooks immediately after the `< 5 ms` attach handshake.
//! 4. Listens on `\\.\pipe\mako-decorator-<user>` for real-time enable/disable, config reload,
//!    theme sync, status queries, and clean shutdown (restoring every native Windows titlebar).

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-decorator is only supported on Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    win_host::run()
}

#[cfg(windows)]
mod win_host {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use decorator_policy::{
        DecoratorConfig, EligibilityDecision, QuarantineLedger, WindowCandidate,
        evaluate_pre_module_scan, evaluate_window, normalize_exe_name,
    };
    use mako_chrome::TrafficLightSide;
    use shell_ipc::{
        DecoratorCommand, DecoratorReply, IpcThemeMode, decode_line, default_decorator_pipe_name,
        encode_line,
    };
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, FreeLibrary, GetLastError, HANDLE, HMODULE, HWND,
        LPARAM, LRESULT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CLOAKED, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_QUERY,
        TOKEN_MANDATORY_LABEL, TokenIntegrityLevel, TokenIsAppContainer,
    };
    use windows::Win32::Storage::FileSystem::{
        FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    use windows::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::Win32::System::SystemInformation::{IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_UNKNOWN};
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetProcessInformation,
        IsWow64Process2, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
        ProcessProtectionLevelInfo, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::Shell::{
        QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_CREATE,
        EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
        EnumWindows, GWL_EXSTYLE, GWL_STYLE, GWLP_USERDATA, GetClassNameW, GetMessageW,
        GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HOOKPROC, HWND_MESSAGE,
        IsIconic, IsWindow, IsWindowVisible, KillTimer, MSG, OBJID_WINDOW, PostMessageW,
        PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SMTO_ABORTIFHUNG,
        SendMessageTimeoutW, SetTimer, SetWindowLongPtrW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, WH_CALLWNDPROC, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        WM_CLOSE, WM_DESTROY, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };
    use windows::core::{BOOL, PCSTR, PCWSTR, PWSTR, w};

    const WM_APP_IPC_CMD: u32 = 0x8000 + 40;
    const WM_APP_CANDIDATE_HWND: u32 = 0x8000 + 41;
    const WM_APP_DESTROYED_HWND: u32 = 0x8000 + 42;
    const SMOKE_TIMER_ID: usize = 9;

    const FLAG_DARK_MODE: u32 = 1 << 0;
    const FLAG_RIGHT_SIDE: u32 = 1 << 1;
    const FLAG_SYNC_THEME: u32 = 1 << 2;

    static HOST_HWND_GLOBAL: AtomicIsize = AtomicIsize::new(0);

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct LoadedDll {
        module: HMODULE,
        bootstrap: HOOKPROC,
    }

    impl Drop for LoadedDll {
        fn drop(&mut self) {
            if !self.module.is_invalid() {
                let _ = unsafe { FreeLibrary(self.module) };
            }
        }
    }

    struct CliArgs {
        config_path: PathBuf,
        force_enable: bool,
        theme_override: Option<bool>,
        smoke_test_ms: Option<u32>,
    }

    impl CliArgs {
        fn parse() -> Self {
            let mut out = Self {
                config_path: DecoratorConfig::default_path(),
                force_enable: false,
                theme_override: None,
                smoke_test_ms: None,
            };
            let mut it = std::env::args().skip(1);
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--config" => {
                        if let Some(p) = it.next() {
                            out.config_path = PathBuf::from(p);
                        }
                    }
                    "--force-enable" => out.force_enable = true,
                    "--dark" => out.theme_override = Some(true),
                    "--light" => out.theme_override = Some(false),
                    "--smoke-test-ms" => {
                        if let Some(ms) = it.next().and_then(|v| v.parse::<u32>().ok()) {
                            out.smoke_test_ms = Some(ms.clamp(50, 30_000));
                        }
                    }
                    _ => {}
                }
            }
            out
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn diag_log(msg: &str) {
        #[cfg(debug_assertions)]
        eprintln!("[mako-decorator] {msg}");

        let path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
            .join("decorator.log");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let line = format!("[{ts}] {msg}\n");
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    }

    fn acquire_single_instance() -> Option<OwnedHandle> {
        let h = unsafe { CreateMutexW(None, false, w!("Local\\MakoDecoratorSingleInstance")) }.ok()?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let _ = unsafe { CloseHandle(h) };
            return None;
        }
        Some(OwnedHandle(h))
    }

    fn load_hook_dll() -> anyhow::Result<LoadedDll> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let dll_path = exe_dir.join("mako_decorator_hook.dll");
        let wide = to_wide_null(&dll_path.to_string_lossy());
        let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
            .with_context(|| format!("failed to load {}", dll_path.display()))?;
        let proc = unsafe {
            GetProcAddress(
                module,
                PCSTR(c"mako_decorator_bootstrap_proc".as_ptr().cast::<u8>()),
            )
        };
        let Some(func) = proc else {
            let _ = unsafe { FreeLibrary(module) };
            anyhow::bail!("missing export mako_decorator_bootstrap_proc in mako_decorator_hook.dll");
        };
        // SAFETY: `mako_decorator_bootstrap_proc` has exact `HOOKPROC` signature.
        let bootstrap: HOOKPROC = Some(unsafe {
            std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
            >(func)
        });
        Ok(LoadedDll { module, bootstrap })
    }

    fn query_token_integrity_rid(token: HANDLE) -> Option<u32> {
        let mut needed: u32 = 0;
        let _ = unsafe { GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed) };
        if needed == 0 || needed > 4096 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        unsafe {
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                needed,
                &mut needed,
            )
        }
        .ok()?;
        let tml = unsafe { &*(buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()) };
        let sid = tml.Label.Sid;
        let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
        if count_ptr.is_null() {
            return None;
        }
        let count = unsafe { *count_ptr };
        if count == 0 {
            return None;
        }
        let rid_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count - 1)) };
        if rid_ptr.is_null() {
            return None;
        }
        Some(unsafe { *rid_ptr })
    }

    fn query_own_integrity_rid() -> u32 {
        let mut tok = HANDLE::default();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) }.is_ok() {
            let owned = OwnedHandle(tok);
            if let Some(rid) = query_token_integrity_rid(owned.0) {
                return rid;
            }
        }
        0x2000 // SECURITY_MANDATORY_MEDIUM_RID fallback
    }

    fn is_d3d_fullscreen_active() -> bool {
        unsafe { SHQueryUserNotificationState() }
            .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
    }

    fn snapshot_loaded_modules(pid: u32) -> Vec<String> {
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) }) else {
            return Vec::new();
        };
        let snap = OwnedHandle(snap);
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut out = Vec::with_capacity(64);
        if unsafe { Module32FirstW(snap.0, &mut entry) }.is_ok() {
            loop {
                let len = entry
                    .szModule
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szModule.len());
                out.push(String::from_utf16_lossy(&entry.szModule[..len]).to_ascii_lowercase());
                if unsafe { Module32NextW(snap.0, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        out
    }

    fn inspect_candidate_read_only(
        hwnd: HWND,
        own_integrity_rid: u32,
        d3d_fullscreen_active: bool,
    ) -> WindowCandidate {
        let mut cand = WindowCandidate {
            hwnd: hwnd.0 as u64,
            d3d_fullscreen_active,
            ..Default::default()
        };

        if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return cand;
        }
        cand.is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        cand.is_minimized = unsafe { IsIconic(hwnd) }.as_bool();

        let mut cloaked: u32 = 0;
        if unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
        }
        .is_ok()
        {
            cand.is_cloaked = cloaked != 0;
        }

        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let frame_mask =
            WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0;
        cand.has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
        cand.is_child = (style & WS_CHILD.0) != 0;
        cand.is_bare_popup = (style & WS_POPUP.0) != 0 && (style & frame_mask) == 0;
        cand.is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
        cand.is_no_activate = (ex_style & WS_EX_NOACTIVATE.0) != 0;
        cand.is_layered = (ex_style & WS_EX_LAYERED.0) != 0;

        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
            cand.width = rc.right - rc.left;
            cand.height = rc.bottom - rc.top;
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if !hmon.is_invalid() {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                    let m = mi.rcMonitor;
                    cand.is_fullscreen_on_monitor = rc.left <= m.left
                        && rc.top <= m.top
                        && rc.right >= m.right
                        && rc.bottom >= m.bottom;
                }
            }
        }

        let mut cls_buf = [0u16; 128];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) }.max(0) as usize;
        cand.class_name = String::from_utf16_lossy(&cls_buf[..cls_len]);

        let mut pid: u32 = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        cand.pid = pid;
        cand.tid = tid;

        // Layer 7 geometry check (pure read-only DWM attribute)
        let mut cap_rc = RECT::default();
        if unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_BUTTON_BOUNDS,
                (&mut cap_rc as *mut RECT).cast::<c_void>(),
                std::mem::size_of::<RECT>() as u32,
            )
        }
        .is_ok()
        {
            let cw = cap_rc.right - cap_rc.left;
            let ch = cap_rc.bottom - cap_rc.top;
            cand.has_standard_dwm_caption_bounds = cw > 24 && (14..=96).contains(&ch);
        }

        if pid == 0 {
            cand.process_query_denied = true;
            return cand;
        }

        // Layer 4: strictly read-only `PROCESS_QUERY_LIMITED_INFORMATION`
        let Ok(proc_h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            cand.process_query_denied = true;
            return cand;
        };
        let proc_h = OwnedHandle(proc_h);

        let mut path_buf = [0u16; 512];
        let mut path_len = path_buf.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(
                proc_h.0,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut path_len,
            )
        }
        .is_ok()
        {
            cand.exe_path = String::from_utf16_lossy(&path_buf[..path_len as usize]);
        }

        // Protected Process / PPL check
        let mut ppl = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
        if unsafe {
            GetProcessInformation(
                proc_h.0,
                ProcessProtectionLevelInfo,
                (&mut ppl as *mut PROCESS_PROTECTION_LEVEL_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
            )
        }
        .is_ok()
        {
            // `PROTECTION_LEVEL_NONE` == 0xFFFF_FFFE (or 0 on older builds). Any other non-zero
            // protection level indicates a Protected Process (PPL / anti-cheat / system service).
            let raw = ppl.ProtectionLevel.0;
            cand.is_protected_process = raw != 0 && raw != 0xFFFF_FFFE;
        }

        // WOW64 architecture check: skip 32-bit processes cleanly in v1 x64 host.
        let mut proc_machine = IMAGE_FILE_MACHINE(0);
        let mut native_machine = IMAGE_FILE_MACHINE(0);
        if unsafe { IsWow64Process2(proc_h.0, &mut proc_machine, Some(&mut native_machine)) }.is_ok()
        {
            cand.is_wow64_mismatch = proc_machine != IMAGE_FILE_MACHINE_UNKNOWN;
        }

        // Token integrity level & AppContainer (UWP) checks
        let mut tok = HANDLE::default();
        if unsafe { OpenProcessToken(proc_h.0, TOKEN_QUERY, &mut tok) }.is_ok() {
            let tok = OwnedHandle(tok);
            if let Some(target_rid) = query_token_integrity_rid(tok.0) {
                cand.is_elevated_above_host = target_rid > own_integrity_rid;
            }
            let mut is_ac: u32 = 0;
            let mut ret_len: u32 = 0;
            if unsafe {
                GetTokenInformation(
                    tok.0,
                    TokenIsAppContainer,
                    Some((&mut is_ac as *mut u32).cast::<c_void>()),
                    std::mem::size_of::<u32>() as u32,
                    &mut ret_len,
                )
            }
            .is_ok()
            {
                cand.is_app_container = is_ac != 0;
            }
        } else {
            // Cannot query token -> treat conservatively as elevated/protected.
            cand.is_elevated_above_host = true;
        }

        cand
    }

    struct AttachedWindow {
        hwnd: HWND,
        tid: u32,
        exe_name: String,
        class_name: String,
    }

    struct IpcRequest {
        cmd: DecoratorCommand,
        reply_tx: Sender<DecoratorReply>,
    }

    struct HostState {
        host_hwnd: HWND,
        host_pid: u32,
        own_integrity_rid: u32,
        config_path: PathBuf,
        config: DecoratorConfig,
        dark_mode: bool,
        quarantine: QuarantineLedger,
        module_cache: HashMap<u32, Vec<String>>,
        attached: HashMap<isize, AttachedWindow>,
        dll: LoadedDll,
        msg_attach: u32,
        msg_detach: u32,
        msg_update_config: u32,
        msg_fault_notify: u32,
        msg_detached_notify: u32,
        ipc_rx: Receiver<IpcRequest>,
    }

    impl HostState {
        fn packed_flags(&self) -> u32 {
            let mut flags = 0u32;
            if self.dark_mode {
                flags |= FLAG_DARK_MODE;
            }
            if self.config.traffic_light_side == TrafficLightSide::Right {
                flags |= FLAG_RIGHT_SIDE;
            }
            if self.config.sync_theme {
                flags |= FLAG_SYNC_THEME;
            }
            flags
        }

        fn evaluate_and_maybe_attach(&mut self, hwnd: HWND) {
            if !self.config.enabled || hwnd.is_invalid() {
                return;
            }
            let raw = hwnd.0 as isize;
            if self.attached.contains_key(&raw) {
                return;
            }

            let d3d_fs = is_d3d_fullscreen_active();
            let mut cand = inspect_candidate_read_only(hwnd, self.own_integrity_rid, d3d_fs);

            // Fast short-circuit BEFORE ever running `TH32CS_SNAPMODULE`!
            if evaluate_pre_module_scan(&cand, &self.config, &self.quarantine)
                != EligibilityDecision::Approve
            {
                return;
            }

            if self.config.exclude_3d_graphics_modules {
                let mods = self
                    .module_cache
                    .entry(cand.pid)
                    .or_insert_with(|| snapshot_loaded_modules(cand.pid))
                    .clone();
                cand.loaded_modules = mods;
            }

            if evaluate_window(&cand, &self.config, &self.quarantine) != EligibilityDecision::Approve
            {
                return;
            }

            self.attach_targeted(hwnd, cand.tid, &cand.exe_path, &cand.class_name);
        }

        fn attach_targeted(&mut self, hwnd: HWND, tid: u32, exe_path: &str, class_name: &str) {
            if tid == 0 {
                return;
            }
            // Targeted per-thread hook ONLY on this approved thread ID (never global `0`!).
            let Ok(hhook) = (unsafe {
                SetWindowsHookExW(
                    WH_CALLWNDPROC,
                    self.dll.bootstrap,
                    Some(self.dll.module.into()),
                    tid,
                )
            }) else {
                return;
            };

            let wparam_packed =
                (self.host_pid as usize) | ((self.packed_flags() as usize) << 32);
            let mut result: usize = 0;
            let sent = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    self.msg_attach,
                    WPARAM(wparam_packed),
                    LPARAM(self.host_hwnd.0 as isize),
                    SMTO_ABORTIFHUNG,
                    150,
                    Some(&mut result),
                )
            };

            // Unhook immediately after handshake (< 5 ms window).
            let _ = unsafe { UnhookWindowsHookEx(hhook) };

            if sent.0 != 0 {
                let exe_name = normalize_exe_name(exe_path);
                self.attached.insert(
                    hwnd.0 as isize,
                    AttachedWindow {
                        hwnd,
                        tid,
                        exe_name: exe_name.clone(),
                        class_name: class_name.to_string(),
                    },
                );
                diag_log(&format!(
                    "attached hwnd=0x{:x} tid={} exe={} class={}",
                    hwnd.0 as usize, tid, exe_name, class_name
                ));
            }
        }

        fn scan_existing_windows(&mut self) {
            if !self.config.enabled {
                return;
            }
            let mut hwnds: Vec<HWND> = Vec::with_capacity(32);
            unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
                if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                    out.push(hwnd);
                }
                BOOL(1)
            }
            let _ = unsafe {
                EnumWindows(Some(enum_cb), LPARAM((&mut hwnds as *mut Vec<HWND>) as isize))
            };
            for hwnd in hwnds {
                self.evaluate_and_maybe_attach(hwnd);
            }
        }

        fn update_all_attached_config(&mut self) {
            let flags = self.packed_flags() as usize;
            let targets: Vec<HWND> = self.attached.values().map(|a| a.hwnd).collect();
            for hwnd in targets {
                if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                    let mut res: usize = 0;
                    let _ = unsafe {
                        SendMessageTimeoutW(
                            hwnd,
                            self.msg_update_config,
                            WPARAM(flags),
                            LPARAM(0),
                            SMTO_ABORTIFHUNG,
                            150,
                            Some(&mut res),
                        )
                    };
                }
            }
        }

        fn detach_all(&mut self) {
            let entries: Vec<AttachedWindow> = self.attached.drain().map(|(_, v)| v).collect();
            for entry in entries {
                if unsafe { IsWindow(Some(entry.hwnd)) }.as_bool() {
                    let mut res: usize = 0;
                    let _ = unsafe {
                        SendMessageTimeoutW(
                            entry.hwnd,
                            self.msg_detach,
                            WPARAM(0),
                            LPARAM(0),
                            SMTO_ABORTIFHUNG,
                            200,
                            Some(&mut res),
                        )
                    };
                    let _ = entry.tid;
                }
            }
            diag_log("detached all decorated windows cleanly");
        }

        fn handle_fault_notify(&mut self, target_raw: isize, fault_code: isize) {
            if let Some(entry) = self.attached.remove(&target_raw) {
                let reason = format!("hook fault code {fault_code}");
                self.quarantine.record_fault(
                    &entry.exe_name,
                    &entry.class_name,
                    reason.clone(),
                    self.config.max_faults_before_quarantine,
                );
                diag_log(&format!(
                    "quarantined exe={} class={} ({})",
                    entry.exe_name, entry.class_name, reason
                ));
            }
        }

        fn handle_ipc_requests(&mut self) {
            while let Ok(req) = self.ipc_rx.try_recv() {
                match req.cmd {
                    DecoratorCommand::ReloadConfig => {
                        if let Ok(next_cfg) = DecoratorConfig::load_or_create(&self.config_path) {
                            let was_enabled = self.config.enabled;
                            self.config = next_cfg;
                            self.module_cache.clear();
                            if !self.config.enabled {
                                self.detach_all();
                            } else if !was_enabled {
                                self.scan_existing_windows();
                            } else {
                                self.update_all_attached_config();
                                self.scan_existing_windows();
                            }
                        }
                        let _ = req.reply_tx.send(DecoratorReply::Ack);
                    }
                    DecoratorCommand::SetTheme { mode } => {
                        self.dark_mode = matches!(mode, IpcThemeMode::Dark);
                        self.update_all_attached_config();
                        let _ = req.reply_tx.send(DecoratorReply::Ack);
                    }
                    DecoratorCommand::DetachAll => {
                        self.detach_all();
                        let _ = req.reply_tx.send(DecoratorReply::Ack);
                    }
                    DecoratorCommand::ClearQuarantine => {
                        self.quarantine.clear();
                        let _ = req.reply_tx.send(DecoratorReply::Ack);
                    }
                    DecoratorCommand::GetStatus => {
                        let _ = req.reply_tx.send(DecoratorReply::Status {
                            enabled: self.config.enabled,
                            attached_count: self.attached.len(),
                            quarantined_count: self.quarantine.len(),
                        });
                    }
                    DecoratorCommand::Shutdown => {
                        self.detach_all();
                        let _ = req.reply_tx.send(DecoratorReply::Ack);
                        unsafe { PostQuitMessage(0) };
                    }
                }
            }
        }
    }

    struct WinEventHooks(Vec<HWINEVENTHOOK>);

    impl WinEventHooks {
        fn install() -> Self {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let ranges: &[(u32, u32)] = &[
                (EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY),
                (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW),
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZEEND),
            ];
            let mut hooks = Vec::with_capacity(ranges.len());
            for &(min_ev, max_ev) in ranges {
                let h = unsafe {
                    SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags)
                };
                if !h.is_invalid() {
                    hooks.push(h);
                }
            }
            Self(hooks)
        }
    }

    impl Drop for WinEventHooks {
        fn drop(&mut self) {
            for h in self.0.drain(..) {
                if !h.is_invalid() {
                    let _ = unsafe { UnhookWinEvent(h) };
                }
            }
        }
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        let is_sys = event == EVENT_SYSTEM_FOREGROUND || event == EVENT_SYSTEM_MINIMIZEEND;
        if !is_sys && (id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid()) {
            return;
        }
        let host_raw = HOST_HWND_GLOBAL.load(Ordering::Acquire);
        if host_raw == 0 {
            return;
        }
        let host_hwnd = HWND(host_raw as *mut c_void);
        let msg = if event == EVENT_OBJECT_DESTROY {
            WM_APP_DESTROYED_HWND
        } else {
            WM_APP_CANDIDATE_HWND
        };
        let _ = unsafe { PostMessageW(Some(host_hwnd), msg, WPARAM(hwnd.0 as usize), LPARAM(0)) };
    }

    struct IpcServerGuard {
        stop: Arc<AtomicBool>,
    }

    impl IpcServerGuard {
        fn start(tx: Sender<IpcRequest>, notify_hwnd: HWND) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);
            let pipe_name = default_decorator_pipe_name();
            let notify_raw = notify_hwnd.0 as isize;

            let _ = std::thread::Builder::new()
                .name("mako-decorator-ipc".to_string())
                .spawn(move || {
                    let wide_pipe = to_wide_null(&pipe_name);
                    while !stop_bg.load(Ordering::Relaxed) {
                        let pipe = unsafe {
                            CreateNamedPipeW(
                                PCWSTR(wide_pipe.as_ptr()),
                                PIPE_ACCESS_DUPLEX,
                                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                                4,
                                4096,
                                4096,
                                0,
                                None,
                            )
                        };
                        if pipe.is_invalid() {
                            std::thread::sleep(std::time::Duration::from_millis(200));
                            continue;
                        }
                        let pipe = OwnedHandle(pipe);
                        let connected = unsafe { ConnectNamedPipe(pipe.0, None) }.is_ok();
                        if stop_bg.load(Ordering::Relaxed) {
                            let _ = unsafe { DisconnectNamedPipe(pipe.0) };
                            break;
                        }
                        if !connected {
                            let _ = unsafe { DisconnectNamedPipe(pipe.0) };
                            continue;
                        }

                        let mut buf = [0u8; 2048];
                        let mut read = 0u32;
                        if unsafe { ReadFile(pipe.0, Some(&mut buf), Some(&mut read), None) }.is_ok()
                            && read > 0
                        {
                            let line = String::from_utf8_lossy(&buf[..read as usize]);
                            if let Ok(cmd) = decode_line::<DecoratorCommand>(&line) {
                                let (rtx, rrx) = mpsc::channel();
                                if tx.send(IpcRequest { cmd, reply_tx: rtx }).is_ok() {
                                    let _ = unsafe {
                                        PostMessageW(
                                            Some(HWND(notify_raw as *mut c_void)),
                                            WM_APP_IPC_CMD,
                                            WPARAM(0),
                                            LPARAM(0),
                                        )
                                    };
                                    if let Ok(reply) =
                                        rrx.recv_timeout(std::time::Duration::from_secs(2))
                                        && let Ok(encoded) = encode_line(&reply)
                                    {
                                        let mut written = 0u32;
                                        let _ = unsafe {
                                            WriteFile(
                                                pipe.0,
                                                Some(encoded.as_bytes()),
                                                Some(&mut written),
                                                None,
                                            )
                                        };
                                        let _ = unsafe { FlushFileBuffers(pipe.0) };
                                    }
                                }
                            }
                        }
                        let _ = unsafe { DisconnectNamedPipe(pipe.0) };
                    }
                });

            Self { stop }
        }
    }

    impl Drop for IpcServerGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    unsafe extern "system" fn host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if raw == 0 {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let cell = unsafe { &*(raw as *const RefCell<HostState>) };
        let Ok(mut st) = cell.try_borrow_mut() else {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        };

        if msg == st.msg_fault_notify {
            st.handle_fault_notify(wparam.0 as isize, lparam.0);
            return LRESULT(0);
        }
        if msg == st.msg_detached_notify {
            st.attached.remove(&(wparam.0 as isize));
            return LRESULT(0);
        }

        match msg {
            WM_APP_CANDIDATE_HWND => {
                let target = HWND(wparam.0 as *mut c_void);
                st.evaluate_and_maybe_attach(target);
                LRESULT(0)
            }
            WM_APP_DESTROYED_HWND => {
                st.attached.remove(&(wparam.0 as isize));
                LRESULT(0)
            }
            WM_APP_IPC_CMD => {
                st.handle_ipc_requests();
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == SMOKE_TIMER_ID => {
                let _ = unsafe { KillTimer(Some(hwnd), SMOKE_TIMER_ID) };
                st.detach_all();
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            WM_CLOSE => {
                st.detach_all();
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let cli = CliArgs::parse();
        let mut config = DecoratorConfig::load_or_create(&cli.config_path)?;
        if cli.force_enable {
            config.enabled = true;
        }
        if !config.enabled {
            diag_log("decorator disabled in config; exiting cleanly with zero hooks");
            return Ok(());
        }

        let Some(_single_instance) = acquire_single_instance() else {
            diag_log("another mako-decorator instance is already running");
            return Ok(());
        };

        let dll = load_hook_dll()?;

        let hmod = unsafe { GetModuleHandleW(None) }?;
        let class_name = w!("MakoDecoratorHostWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hmod.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };

        let host_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                class_name,
                w!("Mako Decorator Host"),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hmod.into()),
                None,
            )
        }
        .context("failed to create message-only host window")?;

        HOST_HWND_GLOBAL.store(host_hwnd.0 as isize, Ordering::Release);

        let (ipc_tx, ipc_rx) = mpsc::channel();
        let _ipc_server = IpcServerGuard::start(ipc_tx, host_hwnd);

        let msg_attach = unsafe { RegisterWindowMessageW(w!("MakoDecorator_Attach_v1")) };
        let msg_detach = unsafe { RegisterWindowMessageW(w!("MakoDecorator_Detach_v1")) };
        let msg_update_config =
            unsafe { RegisterWindowMessageW(w!("MakoDecorator_UpdateConfig_v1")) };
        let msg_fault_notify =
            unsafe { RegisterWindowMessageW(w!("MakoDecorator_FaultNotify_v1")) };
        let msg_detached_notify =
            unsafe { RegisterWindowMessageW(w!("MakoDecorator_DetachedNotify_v1")) };

        let state = RefCell::new(HostState {
            host_hwnd,
            host_pid: unsafe { GetCurrentProcessId() },
            own_integrity_rid: query_own_integrity_rid(),
            config_path: cli.config_path,
            config,
            dark_mode: cli.theme_override.unwrap_or(true),
            quarantine: QuarantineLedger::new(),
            module_cache: HashMap::new(),
            attached: HashMap::new(),
            dll,
            msg_attach,
            msg_detach,
            msg_update_config,
            msg_fault_notify,
            msg_detached_notify,
            ipc_rx,
        });

        unsafe { SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, (&raw const state) as isize) };

        let _hooks = WinEventHooks::install();
        state.borrow_mut().scan_existing_windows();

        if let Some(ms) = cli.smoke_test_ms {
            let _ = unsafe { SetTimer(Some(host_hwnd), SMOKE_TIMER_ID, ms, None) };
        }

        diag_log("mako-decorator host running (out-of-context WinEvent loop)");
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        state.borrow_mut().detach_all();
        unsafe { SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0) };
        HOST_HWND_GLOBAL.store(0, Ordering::Release);
        if unsafe { IsWindow(Some(host_hwnd)) }.as_bool() {
            let _ = unsafe { DestroyWindow(host_hwnd) };
        }
        Ok(())
    }
}
