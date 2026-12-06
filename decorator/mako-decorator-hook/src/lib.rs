//! Isolated, panic-free Win32 titlebar decorator DLL (`mako_decorator_hook.dll`).
//!
//! Architecture & safety guarantees:
//! - Loaded ONLY into windows pre-approved by `mako-decorator.exe`'s 7-layer external safety gate
//!   via targeted per-thread `SetWindowsHookExW(WH_CALLWNDPROC, ..., target_tid)` (never global!).
//! - Uses Comctl32 `SetWindowSubclass` / `RemoveWindowSubclass` / `DefSubclassProc` so subclass
//!   removal is order-independent and never corrupts third-party `GWLP_WNDPROC` chains.
//! - Keeps the target window's `WM_NCCALCSIZE` and DWM frame (`DWMWCP_ROUND`, shadows, Aero Snap,
//!   1px native Win11 border) 100% untouched; synchronizes a lightweight owned layered titlebar
//!   band (`MakoDecoratorBand`) aligned to the exact pixel boundary above the app's menu/client area.
//! - Automatically adapts to each application's real native titlebar color (live unobscured DWM
//!   caption sampling -> `DWMWA_CAPTION_COLOR` -> Windows `ColorPrevalence` AccentColor ->
//!   `DWMWA_USE_IMMERSIVE_DARK_MODE` / `AppsUseLightTheme`) and preserves the app's own small icon
//!   and full title text while rendering standardized `mako-chrome` macOS traffic lights.
//! - Panic-free by construction (`deny(unwrap_used, expect_used, indexing_slicing, panic)`) and
//!   wrapped in `catch_unwind` at every FFI entrypoint (compiled with `--profile release-dll` /
//!   `panic = "unwind"`). Any fault detaches ONLY that HWND, restores the native Windows frame,
//!   and notifies `mako-decorator.exe` to quarantine the app.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[cfg(not(windows))]
pub fn unsupported_platform() {}

#[cfg(windows)]
mod win_hook {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    use mako_chrome::{
        ChromeAction, ChromeAnimation, ChromeClipRect, ChromeRect, ChromeThemeMode,
        TrafficLightMetrics, TrafficLightPalette, TrafficLightRasterCache, TrafficLightSide,
        TrafficLightsLayout, WindowCapabilities, WindowChromeState, fill_top_bar_bgra_corners,
        render_traffic_lights_animated,
    };
    use windows::Win32::Foundation::{
        COLORREF, CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CAPTION_COLOR, DWMWA_EXTENDED_FRAME_BOUNDS,
        DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateCompatibleDC, CreateDIBSection,
        CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
        DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_SWISS, FW_NORMAL,
        GetDC, GetMonitorInfoW, GetPixel, HBITMAP, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MonitorFromWindow, OUT_DEFAULT_PRECIS, RDW_ALLCHILDREN, RDW_FRAME,
        RDW_INVALIDATE, RedrawWindow, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::{
        FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
    };
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
        WaitForMultipleObjects,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
        TrackMouseEvent, VK_MENU,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_DBLCLKS, CS_NOCLOSE, CWPSTRUCT, CallNextHookEx, CreateWindowExW, DI_NORMAL,
        DefWindowProcW, DestroyWindow, DrawIconEx, GA_ROOT, GCL_STYLE, GCLP_HICON, GCLP_HICONSM,
        GWL_STYLE, GWLP_USERDATA, GetAncestor, GetClassLongPtrW, GetCursorPos, GetForegroundWindow,
        GetLastActivePopup, GetMenuBarInfo, GetMenuState, GetSystemMenu, GetWindowLongPtrW,
        GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HICON, HTCAPTION, HTCLIENT,
        HTTRANSPARENT, ICON_SMALL, ICON_SMALL2, IDC_ARROW, IsIconic, IsWindow, IsWindowVisible,
        IsZoomed, KillTimer, LoadCursorW, MENUBARINFO, MF_BYCOMMAND, MF_DISABLED, MF_GRAYED,
        OBJID_MENU, PostMessageW, RegisterClassExW, RegisterWindowMessageW, SC_CLOSE, SC_MAXIMIZE,
        SC_MINIMIZE, SC_RESTORE, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYFRAME,
        SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageTimeoutW,
        SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, ULW_ALPHA, UPDATELAYEREDWINDOWINFO,
        UpdateLayeredWindow, UpdateLayeredWindowIndirect, WM_DPICHANGED, WM_ENABLE, WM_GETICON, WM_INITMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOVE, WM_NCACTIVATE, WM_NCDESTROY, WM_NCHITTEST,
        WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SETICON, WM_SETTINGCHANGE, WM_SETTEXT, WM_SIZE,
        WM_STYLECHANGED, WM_SYSCOLORCHANGE, WM_SYSCOMMAND, WM_THEMECHANGED, WM_TIMER,
        WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME, WindowFromPoint,
    };
    use windows::core::{BOOL, PCWSTR, w};

    const SUBCLASS_ID: usize = 0x4D41_4B4F; // "MAKO"
    const ANIM_TIMER_ID: usize = 1;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;
    const DWMWA_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    const CLR_INVALID: u32 = 0xFFFF_FFFF;

    const FLAG_DARK_MODE: u32 = 1 << 0;
    const FLAG_RIGHT_SIDE: u32 = 1 << 1;
    const FLAG_SYNC_THEME: u32 = 1 << 2;

    const FAULT_ATTACH_FAILED: isize = 1;
    const FAULT_RENDER_FAILED: isize = 2;
    const FAULT_PANIC_CAUGHT: isize = 3;

    struct ProtocolMsgs {
        attach: u32,
        detach: u32,
        update_config: u32,
        fault_notify: u32,
        detached_notify: u32,
    }

    static MSGS: OnceLock<ProtocolMsgs> = OnceLock::new();
    static ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static STOP_EVENT: AtomicIsize = AtomicIsize::new(0);
    static WATCH_HOST_PID: AtomicU32 = AtomicU32::new(0);
    static ACTIVE_HWNDS: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();

    fn msgs() -> &'static ProtocolMsgs {
        MSGS.get_or_init(|| unsafe {
            ProtocolMsgs {
                attach: RegisterWindowMessageW(w!("MakoDecorator_Attach_v1")),
                detach: RegisterWindowMessageW(w!("MakoDecorator_Detach_v1")),
                update_config: RegisterWindowMessageW(w!("MakoDecorator_UpdateConfig_v1")),
                fault_notify: RegisterWindowMessageW(w!("MakoDecorator_FaultNotify_v1")),
                detached_notify: RegisterWindowMessageW(w!("MakoDecorator_DetachedNotify_v1")),
            }
        })
    }

    fn active_hwnd_registry() -> &'static Mutex<Vec<isize>> {
        ACTIVE_HWNDS.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn register_active_hwnd(hwnd: HWND, host_pid: u32) {
        if let Ok(mut list) = active_hwnd_registry().lock() {
            let raw = hwnd.0 as isize;
            if !list.contains(&raw) {
                list.push(raw);
            }
        }
        let prev = ACTIVE_COUNT.fetch_add(1, Ordering::AcqRel);
        if prev == 0 {
            start_self_pin_and_host_watchdog(host_pid);
        }
    }

    fn unregister_active_hwnd(hwnd: HWND) {
        let mut removed = false;
        if let Ok(mut list) = active_hwnd_registry().lock() {
            let raw = hwnd.0 as isize;
            if let Some(pos) = list.iter().position(|&h| h == raw) {
                list.swap_remove(pos);
                removed = true;
            }
        }
        if removed {
            let prev = ACTIVE_COUNT.fetch_sub(1, Ordering::AcqRel);
            if prev == 1 {
                let ev_raw = STOP_EVENT.load(Ordering::Acquire);
                if ev_raw != 0 {
                    // SAFETY: Signals the kernel-wait watchdog thread so it safely unloads the DLL.
                    let _ = unsafe { SetEvent(HANDLE(ev_raw as *mut c_void)) };
                }
            }
        }
    }

    fn start_self_pin_and_host_watchdog(host_pid: u32) {
        WATCH_HOST_PID.store(host_pid, Ordering::Release);

        // Pin our own DLL module handle so Windows never unmaps us while a subclass is live.
        let mut self_mod = HMODULE::default();
        let pin_ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(mako_decorator_bootstrap_proc as *const u16),
                &mut self_mod,
            )
        }
        .is_ok();
        if !pin_ok || self_mod.is_invalid() {
            return;
        }

        let stop_ev = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(ev) if !ev.is_invalid() => ev,
            _ => return,
        };
        STOP_EVENT.store(stop_ev.0 as isize, Ordering::Release);

        let host_proc = if host_pid != 0 {
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, host_pid) }.ok()
        } else {
            None
        };

        let mod_raw = self_mod.0 as isize;
        let stop_raw = stop_ev.0 as isize;
        let host_raw = host_proc.map_or(0isize, |h| h.0 as isize);

        let spawned = std::thread::Builder::new()
            .name("mako-dec-watch".to_string())
            .stack_size(128 * 1024)
            .spawn(move || {
                watchdog_thread_main(mod_raw, stop_raw, host_raw);
            });
        if spawned.is_err() {
            STOP_EVENT.store(0, Ordering::Release);
            unsafe {
                let _ = CloseHandle(stop_ev);
                if let Some(hp) = host_proc {
                    let _ = CloseHandle(hp);
                }
            }
        }
    }

    fn watchdog_thread_main(mod_raw: isize, stop_raw: isize, host_raw: isize) {
        let stop_ev = HANDLE(stop_raw as *mut c_void);
        let host_h = if host_raw != 0 {
            Some(HANDLE(host_raw as *mut c_void))
        } else {
            None
        };

        // Block at 0.00% CPU until either `mako-decorator.exe` exits OR `ACTIVE_COUNT` hits 0.
        if let Some(hp) = host_h {
            let handles = [stop_ev, hp];
            let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            // `WAIT_OBJECT_0 + 1` means `host_proc` terminated while windows may still be attached.
            if waited.0 == 1 {
                let detach_msg = msgs().detach;
                let snapshot: Vec<isize> = active_hwnd_registry()
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                for raw in snapshot {
                    let target = HWND(raw as *mut c_void);
                    if unsafe { IsWindow(Some(target)) }.as_bool() {
                        let _ = unsafe {
                            PostMessageW(Some(target), detach_msg, WPARAM(0), LPARAM(0))
                        };
                    }
                }
                let _ = unsafe { WaitForMultipleObjects(&[stop_ev], false, 750) };
            }
        } else {
            let _ = unsafe { WaitForMultipleObjects(&[stop_ev], false, INFINITE) };
        }

        STOP_EVENT.store(0, Ordering::Release);
        unsafe {
            let _ = CloseHandle(stop_ev);
            if let Some(hp) = host_h {
                let _ = CloseHandle(hp);
            }
        }

        std::thread::sleep(std::time::Duration::from_millis(30));

        if ACTIVE_COUNT.load(Ordering::Acquire) == 0 && mod_raw != 0 {
            let hmod = HMODULE(mod_raw as *mut c_void);
            unsafe { FreeLibraryAndExitThread(hmod, 0) };
        }
    }

    #[inline]
    fn colorref_to_argb(cr: u32) -> u32 {
        let r = cr & 0xFF;
        let g = (cr >> 8) & 0xFF;
        let b = (cr >> 16) & 0xFF;
        0xFF00_0000 | (r << 16) | (g << 8) | b
    }

    #[inline]
    fn argb_luma(argb: u32) -> f32 {
        let r = ((argb >> 16) & 0xFF) as f32 / 255.0;
        let g = ((argb >> 8) & 0xFF) as f32 / 255.0;
        let b = (argb & 0xFF) as f32 / 255.0;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn read_hkcu_dword(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some((&mut data as *mut u32).cast::<c_void>()),
                Some(&mut size),
            )
        };
        if status.is_ok() { Some(data) } else { None }
    }

    /// Reads the live native DWM titlebar RGB color of `target_hwnd` while `band_hwnd` is hidden.
    ///
    /// Samples 5 unobstructed points along the top 3-pixel padding strip of the caption bar
    /// (verified via `WindowFromPoint` -> `GetAncestor(GA_ROOT) == target_hwnd`) and takes the
    /// median RGB, matching custom `DWMWA_CAPTION_COLOR`, `DWMWA_USE_IMMERSIVE_DARK_MODE`,
    /// Windows accent titlebars, and classic light/dark apps automatically.
    fn sample_live_caption_argb(target_hwnd: HWND, vis_rc: RECT, scale: f32) -> Option<u32> {
        let w = vis_rc.right - vis_rc.left;
        if w < 180 {
            return None;
        }
        let sample_y = vis_rc.top + (3.0 * scale).round().clamp(2.0, 6.0) as i32;
        // Spread points across the upper caption strip away from window corners and right buttons.
        let right_safe = (vis_rc.right - (155.0 * scale).round() as i32).max(vis_rc.left + 32);
        let left_safe = (vis_rc.left + (48.0 * scale).round() as i32).min(right_safe);
        let span = (right_safe - left_safe).max(1);

        let screen_dc = unsafe { GetDC(None) };
        if screen_dc.is_invalid() {
            return None;
        }

        let mut samples_r = [0u32; 5];
        let mut samples_g = [0u32; 5];
        let mut samples_b = [0u32; 5];
        let mut count = 0usize;

        for i in 0..5usize {
            let x = left_safe + (span * (i as i32 + 1)) / 6;
            let pt = POINT { x, y: sample_y };
            let hit = unsafe { WindowFromPoint(pt) };
            let root = if hit.is_invalid() {
                HWND::default()
            } else {
                unsafe { GetAncestor(hit, GA_ROOT) }
            };
            if root != target_hwnd {
                continue;
            }
            let cr = unsafe { GetPixel(screen_dc, x, sample_y) };
            if cr.0 != CLR_INVALID {
                let argb = colorref_to_argb(cr.0);
                if let (Some(sr), Some(sg), Some(sb)) = (
                    samples_r.get_mut(count),
                    samples_g.get_mut(count),
                    samples_b.get_mut(count),
                ) {
                    *sr = (argb >> 16) & 0xFF;
                    *sg = (argb >> 8) & 0xFF;
                    *sb = argb & 0xFF;
                    count += 1;
                }
            }
        }
        let _ = unsafe { ReleaseDC(None, screen_dc) };

        if count == 0 {
            return None;
        }
        if let (Some(rs), Some(gs), Some(bs)) = (
            samples_r.get_mut(..count),
            samples_g.get_mut(..count),
            samples_b.get_mut(..count),
        ) {
            rs.sort_unstable();
            gs.sort_unstable();
            bs.sort_unstable();
            let mid = count / 2;
            if let (Some(&r), Some(&g), Some(&b)) = (rs.get(mid), gs.get(mid), bs.get(mid)) {
                return Some(0xFF00_0000 | (r << 16) | (g << 8) | b);
            }
        }
        None
    }

    /// Derives a subtle Windows 11-faithful inactive caption color from the sampled active color.
    fn derive_inactive_bg(active_argb: u32) -> u32 {
        let luma = argb_luma(active_argb);
        if luma > 0.92 {
            // Pure white Win11 light titlebar -> soft Win11 light inactive `#F3F3F3`.
            0xFF_F3F3F3
        } else if luma < 0.20 {
            // Dark titlebars (like `#202020` / Notepad++ dark) keep the same seamless surface color
            // when inactive on Windows 11 and indicate inactivity via muted text & traffic lights.
            active_argb
        } else {
            // Colored accent titlebars soften slightly toward neutral gray when inactive.
            let r = (((active_argb >> 16) & 0xFF) * 3 + 235) / 4;
            let g = (((active_argb >> 8) & 0xFF) * 3 + 235) / 4;
            let b = ((active_argb & 0xFF) * 3 + 235) / 4;
            0xFF00_0000 | (r << 16) | (g << 8) | b
        }
    }

    fn query_window_small_icon(target_hwnd: HWND, dpi: u32) -> Option<HICON> {
        let mut res: usize = 0;
        let got_small2 = unsafe {
            SendMessageTimeoutW(
                target_hwnd,
                WM_GETICON,
                WPARAM(ICON_SMALL2 as usize),
                LPARAM(dpi as isize),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            )
        };
        if got_small2.0 != 0 && res != 0 {
            return Some(HICON(res as *mut c_void));
        }
        res = 0;
        let got_small = unsafe {
            SendMessageTimeoutW(
                target_hwnd,
                WM_GETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(dpi as isize),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            )
        };
        if got_small.0 != 0 && res != 0 {
            return Some(HICON(res as *mut c_void));
        }
        let cls_sm = unsafe { GetClassLongPtrW(target_hwnd, GCLP_HICONSM) };
        if cls_sm != 0 {
            return Some(HICON(cls_sm as *mut c_void));
        }
        let cls_big = unsafe { GetClassLongPtrW(target_hwnd, GCLP_HICON) };
        if cls_big != 0 {
            return Some(HICON(cls_big as *mut c_void));
        }
        None
    }

    struct BandDib {
        mem_dc: HDC,
        bitmap: HBITMAP,
        old_obj: HGDIOBJ,
        bits: *mut u32,
        width: u32,
        height: u32,
    }

    impl BandDib {
        fn new(width: u32, height: u32) -> Option<Self> {
            let w = width.max(1);
            let h = height.max(1);
            let mem_dc = unsafe { CreateCompatibleDC(None) };
            if mem_dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw_bits: *mut c_void = std::ptr::null_mut();
            let bitmap = match unsafe {
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0)
            } {
                Ok(b) if !b.is_invalid() && !raw_bits.is_null() => b,
                _ => {
                    let _ = unsafe { DeleteDC(mem_dc) };
                    return None;
                }
            };
            let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
            Some(Self {
                mem_dc,
                bitmap,
                old_obj,
                bits: raw_bits.cast::<u32>(),
                width: w,
                height: h,
            })
        }

        fn pixels_mut(&mut self) -> Option<&mut [u32]> {
            let len = (self.width as usize).checked_mul(self.height as usize)?;
            if self.bits.is_null() || len == 0 {
                return None;
            }
            Some(unsafe { std::slice::from_raw_parts_mut(self.bits, len) })
        }
    }

    impl Drop for BandDib {
        fn drop(&mut self) {
            unsafe {
                if !self.mem_dc.is_invalid() {
                    if !self.old_obj.is_invalid() {
                        let _ = SelectObject(self.mem_dc, self.old_obj);
                    }
                    let _ = DeleteDC(self.mem_dc);
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                }
            }
        }
    }

    struct BandFont {
        font: HFONT,
        px_height: i32,
    }

    impl BandFont {
        fn for_scale(scale: f32) -> Self {
            // Exact Windows 11 native caption font: Segoe UI 9pt (`12px` at 96 DPI), regular weight.
            let px = -((12.0 * scale.clamp(0.75, 4.0)).round() as i32);
            let font = unsafe {
                CreateFontW(
                    px,
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    FF_SWISS.0 as u32,
                    w!("Segoe UI"),
                )
            };
            Self {
                font,
                px_height: px,
            }
        }
    }

    impl Drop for BandFont {
        fn drop(&mut self) {
            if !self.font.is_invalid() {
                let _ = unsafe { DeleteObject(HGDIOBJ(self.font.0)) };
            }
        }
    }

    struct BandGeometry {
        band_rect: RECT,
        vis_rc: RECT,
        scale: f32,
        dpi: u32,
        maximized: bool,
        /// `true` when right-side mode only patches the `[ - [] X ]` caption button box.
        buttons_only_patch: bool,
    }

    struct DecoratedWindowState {
        target_hwnd: HWND,
        band_hwnd: HWND,
        host_notify_hwnd: HWND,
        flags: u32,
        chrome: WindowChromeState,
        chrome_anim: ChromeAnimation,
        tl_layout: TrafficLightsLayout,
        raster_cache: TrafficLightRasterCache,
        dib: Option<BandDib>,
        font: Option<BandFont>,
        cached_icon: Option<HICON>,
        sampled_active_bg: Option<u32>,
        sampled_inactive_bg: Option<u32>,
        cached_bg_argb: u32,
        cached_is_dark_bg: bool,
        band_rect: RECT,
        dpi_scale: f32,
        buttons_only_patch: bool,
        tracking_leave: bool,
        band_visible: bool,
        anim_timer_running: bool,
        last_anim_tick: Option<Instant>,
        detaching: bool,
    }

    impl DecoratedWindowState {
        fn side(&self) -> TrafficLightSide {
            if (self.flags & FLAG_RIGHT_SIDE) != 0 {
                TrafficLightSide::Right
            } else {
                TrafficLightSide::Left
            }
        }

        fn query_capabilities(hwnd: HWND) -> WindowCapabilities {
            // If a modal dialog has disabled this parent window (`EnableWindow(hwnd, FALSE)`),
            // ALL traffic lights enter the frosted milky-gray disabled state immediately.
            if !unsafe { IsWindowEnabled(hwnd) }.as_bool() {
                return WindowCapabilities {
                    closable: false,
                    minimizable: false,
                    maximizable: false,
                    resizable: false,
                };
            }

            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
            let cls_style = unsafe { GetClassLongPtrW(hwnd, GCL_STYLE) } as u32;
            let mut closable = (cls_style & CS_NOCLOSE.0) == 0;
            let mut minimizable = (style & WS_MINIMIZEBOX.0) != 0;
            let mut maximizable = (style & WS_MAXIMIZEBOX.0) != 0;

            let sys_menu = unsafe { GetSystemMenu(hwnd, false) };
            if !sys_menu.is_invalid() {
                let disabled_mask = MF_DISABLED.0 | MF_GRAYED.0;
                let close_st = unsafe { GetMenuState(sys_menu, SC_CLOSE, MF_BYCOMMAND) };
                if close_st != u32::MAX && (close_st & disabled_mask) != 0 {
                    closable = false;
                }
                let min_st = unsafe { GetMenuState(sys_menu, SC_MINIMIZE, MF_BYCOMMAND) };
                if min_st != u32::MAX && (min_st & disabled_mask) != 0 {
                    minimizable = false;
                }
                let max_st = unsafe { GetMenuState(sys_menu, SC_MAXIMIZE, MF_BYCOMMAND) };
                if max_st != u32::MAX && (max_st & disabled_mask) != 0 {
                    maximizable = false;
                }
            }

            WindowCapabilities {
                closable,
                minimizable,
                maximizable,
                resizable: (style & WS_THICKFRAME.0) != 0,
            }
        }

        fn sync_chrome_anim(&mut self) {
            self.chrome_anim.sync_targets(&self.chrome);
        }

        fn sync_anim_timer(&mut self) {
            let need = self.band_visible && !self.detaching && self.chrome_anim.is_animating();
            if need && !self.anim_timer_running {
                let _ = unsafe { SetTimer(Some(self.band_hwnd), ANIM_TIMER_ID, 8, None) };
                self.anim_timer_running = true;
                self.last_anim_tick = Some(Instant::now());
            } else if !need && self.anim_timer_running {
                let _ = unsafe { KillTimer(Some(self.band_hwnd), ANIM_TIMER_ID) };
                self.anim_timer_running = false;
                self.last_anim_tick = None;
            }
        }

        /// Resolves the app's real native titlebar background and text colors in exact DWM order.
        fn resolve_native_colors(&self) -> (u32, COLORREF, bool) {
            let focused = self.chrome.focused;

            // 1. Prefer live-sampled caption color captured directly from this window's native DWM bar.
            let sampled_bg = if focused {
                self.sampled_active_bg
            } else {
                self.sampled_inactive_bg
                    .or_else(|| self.sampled_active_bg.map(derive_inactive_bg))
            };

            // 2. Otherwise query `DWMWA_CAPTION_COLOR` (if supported by OS build).
            let dwm_caption_bg = if sampled_bg.is_none() {
                let mut cr: u32 = DWMWA_COLOR_DEFAULT;
                let ok = unsafe {
                    DwmGetWindowAttribute(
                        self.target_hwnd,
                        DWMWA_CAPTION_COLOR,
                        (&mut cr as *mut u32).cast::<c_void>(),
                        std::mem::size_of::<u32>() as u32,
                    )
                }
                .is_ok();
                if ok && cr != DWMWA_COLOR_DEFAULT && cr != DWMWA_COLOR_NONE {
                    Some(colorref_to_argb(cr))
                } else {
                    None
                }
            } else {
                None
            };

            // 3. Otherwise follow Windows Accent titlebar (`ColorPrevalence == 1`) or app/OS theme.
            let bg_argb = if let Some(c) = sampled_bg.or(dwm_caption_bg) {
                c
            } else {
                let prevalence = read_hkcu_dword(
                    w!(r"Software\Microsoft\Windows\DWM"),
                    w!("ColorPrevalence"),
                )
                .unwrap_or(0);
                let accent_bg = if prevalence == 1 {
                    let key = if focused {
                        w!("AccentColor")
                    } else {
                        w!("AccentColorInactive")
                    };
                    read_hkcu_dword(w!(r"Software\Microsoft\Windows\DWM"), key)
                        .map(colorref_to_argb)
                } else {
                    None
                };

                if let Some(acc) = accent_bg {
                    acc
                } else {
                    let app_dark = self.query_app_dark_mode();
                    match (app_dark, focused) {
                        (true, _) => 0xFF_202020,
                        (false, true) => 0xFF_FFFFFF,
                        (false, false) => 0xFF_F3F3F3,
                    }
                }
            };

            let is_dark_bg = argb_luma(bg_argb) < 0.5;

            // Resolve exact text color (`DWMWA_TEXT_COLOR` if set, else luminance-adaptive Win11 text).
            let mut dwm_text: u32 = DWMWA_COLOR_DEFAULT;
            let has_dwm_text = unsafe {
                DwmGetWindowAttribute(
                    self.target_hwnd,
                    DWMWA_TEXT_COLOR,
                    (&mut dwm_text as *mut u32).cast::<c_void>(),
                    std::mem::size_of::<u32>() as u32,
                )
            }
            .is_ok()
                && dwm_text != DWMWA_COLOR_DEFAULT
                && dwm_text != DWMWA_COLOR_NONE;

            let text_colorref = if has_dwm_text && focused {
                COLORREF(dwm_text & 0x00FF_FFFF)
            } else {
                match (is_dark_bg, focused) {
                    (true, true) => COLORREF(0x00_FFFFFF),
                    (true, false) => COLORREF(0x00_9A9A9A),
                    (false, true) => COLORREF(0x00_000000),
                    (false, false) => COLORREF(0x00_767676),
                }
            };

            (bg_argb, text_colorref, is_dark_bg)
        }

        fn query_app_dark_mode(&self) -> bool {
            if (self.flags & FLAG_SYNC_THEME) != 0 {
                let mut val: BOOL = BOOL(0);
                if unsafe {
                    DwmGetWindowAttribute(
                        self.target_hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        (&mut val as *mut BOOL).cast::<c_void>(),
                        std::mem::size_of::<BOOL>() as u32,
                    )
                }
                .is_ok()
                {
                    return val.as_bool();
                }
                // Fallback to Windows system app theme (`AppsUseLightTheme == 0` -> Dark).
                if let Some(use_light) = read_hkcu_dword(
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                    w!("AppsUseLightTheme"),
                ) {
                    return use_light == 0;
                }
            }
            (self.flags & FLAG_DARK_MODE) != 0
        }

        fn try_sample_caption_if_hidden(&mut self, vis_rc: RECT, scale: f32) {
            if self.band_visible {
                return;
            }
            if let Some(sampled) = sample_live_caption_argb(self.target_hwnd, vis_rc, scale) {
                if self.chrome.focused {
                    self.sampled_active_bg = Some(sampled);
                } else {
                    self.sampled_inactive_bg = Some(sampled);
                }
            }
        }

        fn compute_band_geometry(&self) -> Option<BandGeometry> {
            if !unsafe { IsWindow(Some(self.target_hwnd)) }.as_bool()
                || !unsafe { IsWindowVisible(self.target_hwnd) }.as_bool()
                || unsafe { IsIconic(self.target_hwnd) }.as_bool()
            {
                return None;
            }

            let mut win_rc = RECT::default();
            if unsafe { GetWindowRect(self.target_hwnd, &mut win_rc) }.is_err() {
                return None;
            }

            // Detect fullscreen transition dynamically and hide band immediately.
            let hmon = unsafe { MonitorFromWindow(self.target_hwnd, MONITOR_DEFAULTTONEAREST) };
            if !hmon.is_invalid() {
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                    let m = mi.rcMonitor;
                    if win_rc.left <= m.left
                        && win_rc.top <= m.top
                        && win_rc.right >= m.right
                        && win_rc.bottom >= m.bottom
                    {
                        return None;
                    }
                }
            }

            let maximized = unsafe { IsZoomed(self.target_hwnd) }.as_bool();
            let dpi = unsafe { GetDpiForWindow(self.target_hwnd) };
            let dpi_eff = if dpi == 0 { 96 } else { dpi };
            let scale = (dpi_eff as f32 / 96.0).clamp(0.75, 4.0);

            let mut vis_rc = win_rc;
            let _ = unsafe {
                DwmGetWindowAttribute(
                    self.target_hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut vis_rc as *mut RECT).cast::<c_void>(),
                    std::mem::size_of::<RECT>() as u32,
                )
            };

            let outer_left = if maximized {
                let bx = unsafe {
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.left + bx).max(vis_rc.left)
            } else {
                vis_rc.left
            };
            let outer_right = if maximized {
                let bx = unsafe {
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.right - bx).min(vis_rc.right)
            } else {
                vis_rc.right
            };
            let outer_top = if maximized {
                let by = unsafe {
                    GetSystemMetricsForDpi(SM_CYFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.top + by).max(vis_rc.top)
            } else {
                vis_rc.top
            };

            // Measure pixel-exact caption bottom:
            // 1. If the app has a classic Win32 `HMENU` (e.g. Notepad++, 7-Zip), stop at the EXACT
            //    top pixel of its menu bar (`GetMenuBarInfo(OBJID_MENU)`).
            // 2. Otherwise stop at the EXACT top pixel of its client area (`ClientToScreen(0, 0)`).
            // 3. Fallback to `DWMWA_CAPTION_BUTTON_BOUNDS` or DPI system metrics.
            let max_cap_h = (64.0 * scale).round() as i32;
            let min_cap_h = (22.0 * scale).round() as i32;

            let mut mbi = MENUBARINFO {
                cbSize: std::mem::size_of::<MENUBARINFO>() as u32,
                ..Default::default()
            };
            let menu_top = if unsafe { GetMenuBarInfo(self.target_hwnd, OBJID_MENU, 0, &mut mbi) }
                .is_ok()
                && mbi.rcBar.bottom > mbi.rcBar.top
                && mbi.rcBar.top > outer_top
                && (mbi.rcBar.top - outer_top) >= min_cap_h
                && (mbi.rcBar.top - outer_top) <= max_cap_h
            {
                Some(mbi.rcBar.top)
            } else {
                None
            };

            let client_top = if menu_top.is_none() {
                let mut pt0 = POINT { x: 0, y: 0 };
                if unsafe { ClientToScreen(self.target_hwnd, &mut pt0) }.as_bool()
                    && pt0.y > outer_top
                    && (pt0.y - outer_top) >= min_cap_h
                    && (pt0.y - outer_top) <= max_cap_h
                {
                    Some(pt0.y)
                } else {
                    None
                }
            } else {
                None
            };

            let mut cap_bounds = RECT::default();
            let has_cap_bounds = unsafe {
                DwmGetWindowAttribute(
                    self.target_hwnd,
                    DWMWA_CAPTION_BUTTON_BOUNDS,
                    (&mut cap_bounds as *mut RECT).cast::<c_void>(),
                    std::mem::size_of::<RECT>() as u32,
                )
            }
            .is_ok();

            let caption_bottom = if let Some(mt) = menu_top {
                mt
            } else if let Some(ct) = client_top {
                ct
            } else if has_cap_bounds && cap_bounds.bottom >= min_cap_h && cap_bounds.bottom <= max_cap_h {
                outer_top + cap_bounds.bottom
            } else {
                let fallback_h = unsafe {
                    GetSystemMetricsForDpi(SM_CYCAPTION, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CYFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                }
                .max((30.0 * scale).round() as i32);
                outer_top + fallback_h
            };

            // Inset 1px on top/left/right when restored so Windows 11's native 1px outer DWM
            // rounded border remains completely intact around our titlebar!
            let frame_inset = if maximized { 0 } else { 1 };
            let band_top = outer_top + frame_inset;
            let band_right = outer_right - frame_inset;
            let band_bottom = caption_bottom;

            // In Right-side mode, only patch the native `[ - [] X ]` caption buttons area so 100%
            // of the app's own native icon & titlebar text on the left stay completely untouched!
            let (band_left, buttons_only_patch) = if self.side() == TrafficLightSide::Right
                && has_cap_bounds
                && cap_bounds.right > cap_bounds.left
            {
                let patch_w = (cap_bounds.right - cap_bounds.left).max((88.0 * scale).round() as i32);
                let left_edge = (band_right - patch_w).max(outer_left + frame_inset);
                (left_edge, true)
            } else {
                (outer_left + frame_inset, false)
            };

            let width = band_right - band_left;
            let height = band_bottom - band_top;
            if width < 72 || height < 20 {
                return None;
            }

            Some(BandGeometry {
                band_rect: RECT {
                    left: band_left,
                    top: band_top,
                    right: band_right,
                    bottom: band_bottom,
                },
                vis_rc: RECT {
                    left: outer_left,
                    top: outer_top,
                    right: outer_right,
                    bottom: band_bottom,
                },
                scale,
                dpi: dpi_eff,
                maximized,
                buttons_only_patch,
            })
        }

        fn sync_and_paint(&mut self) -> Result<(), ()> {
            let Some(geom) = self.compute_band_geometry() else {
                let _ = unsafe { ShowWindow(self.band_hwnd, SW_HIDE) };
                self.band_visible = false;
                self.sync_anim_timer();
                return Ok(());
            };

            // Sample real native caption color before showing the band for the first time (zero flash).
            self.try_sample_caption_if_hidden(geom.vis_rc, geom.scale);

            if self.cached_icon.is_none() {
                self.cached_icon = query_window_small_icon(self.target_hwnd, geom.dpi);
            }

            self.band_rect = geom.band_rect;
            self.dpi_scale = geom.scale;
            self.buttons_only_patch = geom.buttons_only_patch;
            self.chrome.on_maximized_changed(geom.maximized);
            self.chrome.capabilities = Self::query_capabilities(self.target_hwnd);
            self.chrome_anim.sync_targets(&self.chrome);

            let w = (geom.band_rect.right - geom.band_rect.left).max(1) as u32;
            let h = (geom.band_rect.bottom - geom.band_rect.top).max(1) as u32;
            self.tl_layout = TrafficLightsLayout::compute_centered_in_band(
                ChromeRect::new(0.0, 0.0, w as f32, h as f32),
                self.side(),
                12.0,
                geom.scale,
                TrafficLightMetrics::MACOS_STANDARD,
            );

            self.paint_band(w, h, geom.band_rect.left, geom.band_rect.top, geom.maximized)?;

            let _ = unsafe {
                SetWindowPos(
                    self.band_hwnd,
                    None,
                    geom.band_rect.left,
                    geom.band_rect.top,
                    w as i32,
                    h as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
            let _ = unsafe { ShowWindow(self.band_hwnd, SW_SHOWNA) };
            self.band_visible = true;
            self.sync_anim_timer();
            Ok(())
        }

        fn paint_band(
            &mut self,
            w: u32,
            h: u32,
            screen_x: i32,
            screen_y: i32,
            maximized: bool,
        ) -> Result<(), ()> {
            let need_realloc = match self.dib {
                Some(ref d) => d.width != w || d.height != h,
                None => true,
            };
            if need_realloc {
                self.dib = BandDib::new(w, h);
            }

            let scale = self.dpi_scale;
            let (bg_argb, text_colorref, is_dark_bg) = self.resolve_native_colors();
            self.cached_bg_argb = bg_argb;
            self.cached_is_dark_bg = is_dark_bg;
            // Concentric corner radius inside Windows 11's 1px native outer rounded border (7px inner).
            let corner_r = if maximized { 0.0 } else { (7.0 * scale).round() };

            let desired_font_px = -((12.0 * scale.clamp(0.75, 4.0)).round() as i32);
            let need_font = match self.font {
                Some(ref f) => f.px_height != desired_font_px,
                None => true,
            };
            if need_font {
                self.font = Some(BandFont::for_scale(scale));
            }

            let dib = self.dib.as_mut().ok_or(())?;
            let mem_dc = dib.mem_dc;
            {
                let pixels = dib.pixels_mut().ok_or(())?;
                // Zero artificial bottom hairline (`0x00_000000`) so the titlebar melts seamlessly
                // into the application's menu bar / client surface.
                fill_top_bar_bgra_corners(
                    pixels,
                    w as usize,
                    h as usize,
                    corner_r,
                    !self.buttons_only_patch,
                    true,
                    bg_argb,
                    0,
                );

                let palette = TrafficLightPalette::for_mode(if is_dark_bg {
                    ChromeThemeMode::Dark
                } else {
                    ChromeThemeMode::Light
                });
                let anim_snap = self.chrome_anim.snapshot();
                render_traffic_lights_animated(
                    pixels,
                    w as usize,
                    h as usize,
                    ChromeClipRect::from_size(w as usize, h as usize),
                    &self.tl_layout,
                    &self.chrome,
                    &anim_snap,
                    &palette,
                    &mut self.raster_cache,
                );
            }

            // In full-titlebar mode (macOS Left traffic lights), preserve the app's own small icon
            // and full title text seamlessly right after the traffic light cluster.
            if !self.buttons_only_patch {
                let mut cursor_x = (self.tl_layout.group_rect.right() + (10.0 * scale).round()) as i32;
                let right_pad = (12.0 * scale).round() as i32;
                let text_right = (w as i32 - right_pad).max(cursor_x);

                // 1. App's native small icon (`16 DIP`, vertically centered)
                let icon_sz = (16.0 * scale).round().clamp(12.0, 32.0) as i32;
                if let Some(hicon) = self.cached_icon
                    && !hicon.is_invalid()
                    && cursor_x + icon_sz + 8 < text_right
                {
                    let iy = ((h as i32 - icon_sz) / 2).max(1);
                    let _ = unsafe {
                        DrawIconEx(mem_dc, cursor_x, iy, hicon, icon_sz, icon_sz, 0, None, DI_NORMAL)
                    };
                    // Restore opaque alpha in the icon rect (classic GDI icon blits can zero alpha).
                    if let Some(pixels) = dib.pixels_mut() {
                        restore_opaque_alpha_rect(
                            pixels,
                            w as usize,
                            h as usize,
                            cursor_x,
                            iy,
                            cursor_x + icon_sz,
                            iy + icon_sz,
                        );
                    }
                    cursor_x += icon_sz + (7.0 * scale).round() as i32;
                }

                // 2. App's full title text in native Windows 11 Segoe UI 9pt
                let text_top = 1i32.min(h as i32);
                let text_bottom = (h as i32 - 1).max(text_top);
                if text_right - cursor_x > 20 && text_bottom - text_top > 8 {
                    let len = unsafe { GetWindowTextLengthW(self.target_hwnd) };
                    if len > 0 {
                        let cap = (len as usize).min(256);
                        let mut buf = vec![0u16; cap + 1];
                        let copied = unsafe { GetWindowTextW(self.target_hwnd, &mut buf) };
                        if copied > 0
                            && let Some(slice) = buf.get_mut(..(copied as usize))
                        {
                            let mut text_rc = RECT {
                                left: cursor_x,
                                top: text_top,
                                right: text_right,
                                bottom: text_bottom,
                            };
                            let old_font = self
                                .font
                                .as_ref()
                                .filter(|f| !f.font.is_invalid())
                                .map(|f| unsafe { SelectObject(mem_dc, HGDIOBJ(f.font.0)) });
                            unsafe {
                                let _ = SetBkMode(mem_dc, TRANSPARENT);
                                let _ = SetTextColor(mem_dc, text_colorref);
                                let _ = DrawTextW(
                                    mem_dc,
                                    slice,
                                    &mut text_rc,
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                                );
                                if let Some(prev) = old_font
                                    && !prev.is_invalid()
                                {
                                    let _ = SelectObject(mem_dc, prev);
                                }
                            }

                            if let Some(pixels) = dib.pixels_mut() {
                                restore_opaque_alpha_rect(
                                    pixels,
                                    w as usize,
                                    h as usize,
                                    cursor_x,
                                    text_top,
                                    text_right,
                                    text_bottom,
                                );
                            }
                        }
                    }
                }
            }

            let pt_dst = POINT {
                x: screen_x,
                y: screen_y,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let sz = SIZE {
                cx: w as i32,
                cy: h as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            unsafe {
                UpdateLayeredWindow(
                    self.band_hwnd,
                    None,
                    Some(&pt_dst),
                    Some(&sz),
                    Some(mem_dc),
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
            }
            .map_err(|_| ())
        }

        /// Ultra-fast dirty-rect repaint used exclusively during 120 Hz traffic light hover/press
        /// animations: zero DWM/Registry queries, zero GDI text/icon redraw, zero heap allocations,
        /// and partial `UpdateLayeredWindowIndirect` uploading ONLY the `~84x28` traffic light box.
        fn paint_traffic_lights_only(&mut self) -> Result<(), ()> {
            let w = (self.band_rect.right - self.band_rect.left).max(1) as u32;
            let h = (self.band_rect.bottom - self.band_rect.top).max(1) as u32;
            let needs_full = match self.dib {
                Some(ref d) => d.width != w || d.height != h,
                None => true,
            };
            if needs_full {
                return self.paint_band(
                    w,
                    h,
                    self.band_rect.left,
                    self.band_rect.top,
                    self.chrome.maximized,
                );
            }

            let scale = self.dpi_scale;
            let pad = (5.0 * scale).ceil();
            let grp = self.tl_layout.group_rect;
            let x0 = ((grp.x - pad).floor() as i32).clamp(0, w as i32);
            let y0 = ((grp.y - pad).floor() as i32).clamp(0, h as i32);
            let x1 = ((grp.right() + pad).ceil() as i32).clamp(0, w as i32);
            let y1 = ((grp.bottom() + pad).ceil() as i32).clamp(0, h as i32);
            if x0 >= x1 || y0 >= y1 {
                return Ok(());
            }

            let bg_argb = self.cached_bg_argb;
            let is_dark_bg = self.cached_is_dark_bg;
            let corner_r = if self.chrome.maximized {
                0.0
            } else {
                (7.0 * scale).round()
            };
            let round_tl = !self.buttons_only_patch;
            let round_tr = true;
            let w_f = w as f32;
            let solid_bg = mako_chrome::straight_to_premul(bg_argb);

            let dib = self.dib.as_mut().ok_or(())?;
            let mem_dc = dib.mem_dc;
            {
                let pixels = dib.pixels_mut().ok_or(())?;
                let stride = w as usize;
                let ux0 = x0 as usize;
                let ux1 = x1 as usize;
                for y in (y0 as usize)..(y1 as usize) {
                    let fy = y as f32 + 0.5;
                    let row_start = y * stride;
                    let in_corner_band = corner_r > 0.5 && fy < corner_r;
                    if !in_corner_band {
                        if let Some(row) = pixels.get_mut(row_start + ux0..row_start + ux1) {
                            row.fill(solid_bg);
                        }
                    } else {
                        for x in ux0..ux1 {
                            let fx = x as f32 + 0.5;
                            let cov = if round_tl && fx < corner_r {
                                let dx = corner_r - fx;
                                let dy = corner_r - fy;
                                (0.5 - ((dx * dx + dy * dy).sqrt() - corner_r)).clamp(0.0, 1.0)
                            } else if round_tr && fx > w_f - corner_r {
                                let dx = fx - (w_f - corner_r);
                                let dy = corner_r - fy;
                                (0.5 - ((dx * dx + dy * dy).sqrt() - corner_r)).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };
                            if let Some(px) = pixels.get_mut(row_start + x) {
                                *px = if cov <= 1e-3 {
                                    0
                                } else if cov >= 0.999 {
                                    solid_bg
                                } else {
                                    let a = (cov * 255.0 + 0.5) as u32;
                                    let r = ((((bg_argb >> 16) & 0xFF) * a) + 127) / 255;
                                    let g = ((((bg_argb >> 8) & 0xFF) * a) + 127) / 255;
                                    let b = (((bg_argb & 0xFF) * a) + 127) / 255;
                                    (a << 24) | (r << 16) | (g << 8) | b
                                };
                            }
                        }
                    }
                }

                let palette = TrafficLightPalette::for_mode(if is_dark_bg {
                    ChromeThemeMode::Dark
                } else {
                    ChromeThemeMode::Light
                });
                let anim_snap = self.chrome_anim.snapshot();
                render_traffic_lights_animated(
                    pixels,
                    stride,
                    h as usize,
                    ChromeClipRect { x0, y0, x1, y1 },
                    &self.tl_layout,
                    &self.chrome,
                    &anim_snap,
                    &palette,
                    &mut self.raster_cache,
                );
            }

            let pt_dst = POINT {
                x: self.band_rect.left,
                y: self.band_rect.top,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let sz = SIZE {
                cx: w as i32,
                cy: h as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let dirty_rc = RECT {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            };
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: HDC::default(),
                pptDst: &raw const pt_dst,
                psize: &raw const sz,
                hdcSrc: mem_dc,
                pptSrc: &raw const pt_src,
                crKey: COLORREF(0),
                pblend: &raw const blend,
                dwFlags: ULW_ALPHA,
                prcDirty: &raw const dirty_rc,
            };
            if unsafe { UpdateLayeredWindowIndirect(self.band_hwnd, &info) }.as_bool() {
                Ok(())
            } else {
                Err(())
            }
        }

        fn dispatch_action(&self, action: ChromeAction) {
            let cmd = match action {
                ChromeAction::Close => SC_CLOSE,
                ChromeAction::Minimize => SC_MINIMIZE,
                ChromeAction::ToggleMaximize => {
                    if unsafe { IsZoomed(self.target_hwnd) }.as_bool() {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    }
                }
            };
            let _ = unsafe {
                PostMessageW(
                    Some(self.target_hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(cmd as usize),
                    LPARAM(0),
                )
            };
        }
    }

    fn restore_opaque_alpha_rect(
        pixels: &mut [u32],
        stride: usize,
        height: usize,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) {
        let rx0 = (x0.max(0) as usize).min(stride);
        let rx1 = (x1.max(0) as usize).min(stride);
        let ry0 = (y0.max(0) as usize).min(height);
        let ry1 = (y1.max(0) as usize).min(height);
        if rx0 >= rx1 || ry0 >= ry1 {
            return;
        }
        for y in ry0..ry1 {
            let row_start = y * stride;
            if let Some(row) = pixels.get_mut(row_start + rx0..row_start + rx1) {
                for px in row {
                    *px |= 0xFF00_0000;
                }
            }
        }
    }

    fn ensure_band_class_registered() -> bool {
        let mut self_mod = HMODULE::default();
        let _ = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(mako_decorator_bootstrap_proc as *const u16),
                &mut self_mod,
            )
        };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(band_wnd_proc),
            hInstance: self_mod.into(),
            hCursor: cursor,
            lpszClassName: w!("MakoDecoratorBand"),
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };
        true
    }

    fn post_host_fault(host_notify: HWND, target: HWND, fault_code: isize) {
        if !host_notify.is_invalid() {
            let _ = unsafe {
                PostMessageW(
                    Some(host_notify),
                    msgs().fault_notify,
                    WPARAM(target.0 as usize),
                    LPARAM(fault_code),
                )
            };
        }
    }

    fn post_host_detached(host_notify: HWND, target: HWND) {
        if !host_notify.is_invalid() {
            let _ = unsafe {
                PostMessageW(
                    Some(host_notify),
                    msgs().detached_notify,
                    WPARAM(target.0 as usize),
                    LPARAM(0),
                )
            };
        }
    }

    fn attach_target_window(target: HWND, host_pid: u32, flags: u32, host_notify: HWND) {
        if target.is_invalid() || !unsafe { IsWindow(Some(target)) }.as_bool() {
            return;
        }
        if let Ok(list) = active_hwnd_registry().lock()
            && list.contains(&(target.0 as isize))
        {
            return;
        }

        ensure_band_class_registered();

        let mut self_mod = HMODULE::default();
        let _ = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(mako_decorator_bootstrap_proc as *const u16),
                &mut self_mod,
            )
        };

        let band_hwnd = match unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("MakoDecoratorBand"),
                PCWSTR::null(),
                WS_POPUP | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(target),
                None,
                Some(self_mod.into()),
                None,
            )
        } {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                post_host_fault(host_notify, target, FAULT_ATTACH_FAILED);
                return;
            }
        };

        let caps = DecoratedWindowState::query_capabilities(target);
        let mut chrome = WindowChromeState::new(caps);
        chrome.focused = unsafe { GetForegroundWindow() } == target;
        let chrome_anim = ChromeAnimation::from_state(&chrome);

        let state = Box::new(RefCell::new(DecoratedWindowState {
            target_hwnd: target,
            band_hwnd,
            host_notify_hwnd: host_notify,
            flags,
            chrome,
            chrome_anim,
            tl_layout: TrafficLightsLayout::default(),
            raster_cache: TrafficLightRasterCache::new(),
            dib: None,
            font: None,
            cached_icon: None,
            sampled_active_bg: None,
            sampled_inactive_bg: None,
            cached_bg_argb: 0xFF_202020,
            cached_is_dark_bg: true,
            band_rect: RECT::default(),
            dpi_scale: 1.0,
            buttons_only_patch: false,
            tracking_leave: false,
            band_visible: false,
            anim_timer_running: false,
            last_anim_tick: None,
            detaching: false,
        }));
        let state_ptr = Box::into_raw(state);

        unsafe { SetWindowLongPtrW(band_hwnd, GWLP_USERDATA, state_ptr as isize) };

        let ok = unsafe {
            SetWindowSubclass(
                target,
                Some(chrome_subclass_proc),
                SUBCLASS_ID,
                state_ptr as usize,
            )
        }
        .as_bool();

        if !ok {
            unsafe {
                SetWindowLongPtrW(band_hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(band_hwnd);
                drop(Box::from_raw(state_ptr));
            }
            post_host_fault(host_notify, target, FAULT_ATTACH_FAILED);
            return;
        }

        register_active_hwnd(target, host_pid);

        let init_ok = unsafe { &*state_ptr }
            .try_borrow_mut()
            .ok()
            .and_then(|mut s| s.sync_and_paint().ok())
            .is_some();
        if !init_ok {
            detach_window_cleanly(target, state_ptr, Some(FAULT_RENDER_FAILED));
        }
    }

    fn detach_window_cleanly(
        target: HWND,
        state_ptr: *mut RefCell<DecoratedWindowState>,
        fault_code: Option<isize>,
    ) {
        if state_ptr.is_null() {
            return;
        }
        let (band_hwnd, host_notify) = {
            let cell = unsafe { &*state_ptr };
            let Ok(mut st) = cell.try_borrow_mut() else {
                return;
            };
            if st.detaching {
                return;
            }
            st.detaching = true;
            (st.band_hwnd, st.host_notify_hwnd)
        };

        let _ = unsafe { RemoveWindowSubclass(target, Some(chrome_subclass_proc), SUBCLASS_ID) };

        if !band_hwnd.is_invalid() && unsafe { IsWindow(Some(band_hwnd)) }.as_bool() {
            let _ = unsafe { KillTimer(Some(band_hwnd), ANIM_TIMER_ID) };
            unsafe { SetWindowLongPtrW(band_hwnd, GWLP_USERDATA, 0) };
            let _ = unsafe { DestroyWindow(band_hwnd) };
        }

        unsafe { drop(Box::from_raw(state_ptr)) };

        if !target.is_invalid() && unsafe { IsWindow(Some(target)) }.as_bool() {
            let _ = unsafe {
                RedrawWindow(
                    Some(target),
                    None,
                    None,
                    RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN,
                )
            };
        }

        if let Some(code) = fault_code {
            post_host_fault(host_notify, target, code);
        } else {
            post_host_detached(host_notify, target);
        }
        unregister_active_hwnd(target);
    }

    /// Exported `WH_CALLWNDPROC` bootstrap callback installed ONLY on pre-approved thread IDs
    /// for the brief attach handshake (< 5 ms) and immediately unhooked by `mako-decorator.exe`.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn mako_decorator_bootstrap_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if code >= 0 && lparam.0 != 0 {
                let cwp = unsafe { &*(lparam.0 as *const CWPSTRUCT) };
                if cwp.message == msgs().attach {
                    let host_pid = (cwp.wParam.0 & 0xFFFF_FFFF) as u32;
                    let flags = ((cwp.wParam.0 >> 32) & 0xFFFF_FFFF) as u32;
                    let host_notify = HWND(cwp.lParam.0 as *mut c_void);
                    attach_target_window(cwp.hwnd, host_pid, flags, host_notify);
                }
            }
        }));
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    unsafe extern "system" fn chrome_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid_subclass: usize,
        dw_ref_data: usize,
    ) -> LRESULT {
        let state_ptr = dw_ref_data as *mut RefCell<DecoratedWindowState>;
        let m = msgs();

        if msg == m.detach {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                detach_window_cleanly(hwnd, state_ptr, None);
            }));
            return LRESULT(0);
        }

        if msg == WM_NCDESTROY {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                detach_window_cleanly(hwnd, state_ptr, None);
            }));
            return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        }

        if msg == m.update_config {
            let res = catch_unwind(AssertUnwindSafe(|| {
                if !state_ptr.is_null()
                    && let Ok(mut st) = unsafe { &*state_ptr }.try_borrow_mut()
                {
                    st.flags = (wparam.0 & 0xFFFF_FFFF) as u32;
                    if st.sync_and_paint().is_err() {
                        drop(st);
                        detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                    }
                }
            }));
            if res.is_err() {
                detach_window_cleanly(hwnd, state_ptr, Some(FAULT_PANIC_CAUGHT));
            }
            return LRESULT(0);
        }

        let def_res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };

        let handled = catch_unwind(AssertUnwindSafe(|| {
            if state_ptr.is_null() {
                return;
            }
            let cell = unsafe { &*state_ptr };
            match msg {
                WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE | WM_SETTEXT | WM_DPICHANGED
                | WM_ENABLE | WM_STYLECHANGED | WM_INITMENU => {
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                        && st.sync_and_paint().is_err()
                    {
                        drop(st);
                        detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                    }
                }
                WM_SETICON => {
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                    {
                        st.cached_icon = None;
                        if st.sync_and_paint().is_err() {
                            drop(st);
                            detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                        }
                    }
                }
                WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE
                | WM_DWMCOLORIZATIONCOLORCHANGED => {
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                    {
                        // Re-sample native titlebar color cleanly after an in-app or OS theme change.
                        let _ = unsafe { ShowWindow(st.band_hwnd, SW_HIDE) };
                        st.band_visible = false;
                        st.sampled_active_bg = None;
                        st.sampled_inactive_bg = None;
                        if st.sync_and_paint().is_err() {
                            drop(st);
                            detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                        }
                    }
                }
                WM_NCACTIVATE => {
                    let active = wparam.0 != 0;
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                    {
                        let changed = st.chrome.on_focus_changed(active);
                        if changed {
                            st.sync_chrome_anim();
                        }
                        if active && st.sampled_active_bg.is_none() {
                            let _ = unsafe { ShowWindow(st.band_hwnd, SW_HIDE) };
                            st.band_visible = false;
                        }
                        if (changed || !st.band_visible) && st.sync_and_paint().is_err() {
                            drop(st);
                            detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                        }
                    }
                }
                _ => {}
            }
        }));

        if handled.is_err() {
            detach_window_cleanly(hwnd, state_ptr, Some(FAULT_PANIC_CAUGHT));
        }

        def_res
    }

    #[inline]
    fn lo_i16(v: isize) -> f32 {
        (v as i16) as f32
    }

    #[inline]
    fn hi_i16(v: isize) -> f32 {
        ((v >> 16) as i16) as f32
    }

    unsafe extern "system" fn band_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if raw == 0 {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let state_ptr = raw as *mut RefCell<DecoratedWindowState>;

        let result = catch_unwind(AssertUnwindSafe(|| {
            let cell = unsafe { &*state_ptr };
            let Ok(mut st) = cell.try_borrow_mut() else {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            };
            if st.detaching {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }

            match msg {
                WM_TIMER if wparam.0 == ANIM_TIMER_ID => {
                    let now = Instant::now();
                    let dt = st
                        .last_anim_tick
                        .map_or(1.0 / 120.0, |prev| (now - prev).as_secs_f32())
                        .clamp(0.002, 0.05);
                    st.last_anim_tick = Some(now);
                    let still = st.chrome_anim.step(dt);
                    let _ = st.paint_traffic_lights_only();
                    if !still {
                        st.sync_anim_timer();
                    }
                    LRESULT(0)
                }
                WM_NCHITTEST => {
                    if !st.chrome.maximized && st.chrome.capabilities.resizable {
                        let sy = hi_i16(lparam.0);
                        let local_y = sy - st.band_rect.top as f32;
                        let border = (TrafficLightMetrics::MACOS_STANDARD.resize_border * st.dpi_scale)
                            .round()
                            .max(4.0);
                        if local_y < border {
                            return LRESULT(HTTRANSPARENT as isize);
                        }
                    }
                    LRESULT(HTCLIENT as isize)
                }
                WM_MOUSEMOVE => {
                    if !st.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                            st.tracking_leave = true;
                        }
                    }
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    let alt_held = (unsafe { GetKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) != 0;
                    let tl = st.tl_layout;
                    let dirty = st.chrome.on_pointer_move(&tl, x, y)
                        | st.chrome.on_alt_changed(alt_held);
                    if dirty {
                        st.sync_chrome_anim();
                        if !st.anim_timer_running {
                            let _ = st.chrome_anim.step(1.0 / 120.0);
                            let _ = st.paint_traffic_lights_only();
                        }
                        st.sync_anim_timer();
                    }
                    LRESULT(0)
                }
                WM_MOUSELEAVE => {
                    st.tracking_leave = false;
                    if st.chrome.on_pointer_leave() {
                        st.sync_chrome_anim();
                        if !st.anim_timer_running {
                            let _ = st.chrome_anim.step(1.0 / 120.0);
                            let _ = st.paint_traffic_lights_only();
                        }
                        st.sync_anim_timer();
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDOWN => {
                    // When a modal dialog has disabled `target_hwnd`, focus the active modal popup
                    // instead of interacting with the disabled parent titlebar.
                    if !unsafe { IsWindowEnabled(st.target_hwnd) }.as_bool() {
                        let popup = unsafe { GetLastActivePopup(st.target_hwnd) };
                        drop(st);
                        if !popup.is_invalid() {
                            let _ = unsafe { SetForegroundWindow(popup) };
                        }
                        return LRESULT(0);
                    }
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    let tl = st.tl_layout;
                    if let Some(kind) = tl.hit_button(x, y) {
                        if st.chrome.capabilities.is_enabled(kind) {
                            unsafe { SetCapture(hwnd) };
                            if st.chrome.on_pointer_down(&tl, x, y) {
                                st.sync_chrome_anim();
                                let _ = st.chrome_anim.step(1.0 / 120.0);
                                let _ = st.paint_traffic_lights_only();
                                st.sync_anim_timer();
                            }
                        }
                    } else {
                        let target = st.target_hwnd;
                        let mut pt = POINT::default();
                        let _ = unsafe { GetCursorPos(&mut pt) };
                        let screen_lp = LPARAM(
                            ((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize),
                        );
                        drop(st);
                        unsafe {
                            let _ = SetForegroundWindow(target);
                            let _ = SendMessageW(
                                target,
                                WM_NCLBUTTONDOWN,
                                Some(WPARAM(HTCAPTION as usize)),
                                Some(screen_lp),
                            );
                        }
                    }
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    let _ = unsafe { ReleaseCapture() };
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    let tl = st.tl_layout;
                    let upd = st.chrome.on_pointer_up(&tl, x, y);
                    if upd.dirty {
                        st.sync_chrome_anim();
                        let _ = st.chrome_anim.step(1.0 / 120.0);
                        let _ = st.paint_traffic_lights_only();
                        st.sync_anim_timer();
                    }
                    if let Some(action) = upd.action {
                        st.dispatch_action(action);
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDBLCLK => {
                    if !unsafe { IsWindowEnabled(st.target_hwnd) }.as_bool() {
                        return LRESULT(0);
                    }
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    if st.tl_layout.hit_button(x, y).is_none() && st.chrome.capabilities.maximizable {
                        st.dispatch_action(ChromeAction::ToggleMaximize);
                    }
                    LRESULT(0)
                }
                WM_RBUTTONUP => {
                    if !unsafe { IsWindowEnabled(st.target_hwnd) }.as_bool() {
                        return LRESULT(0);
                    }
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    if st.tl_layout.hit_button(x, y).is_none() {
                        let target = st.target_hwnd;
                        let mut pt = POINT::default();
                        let _ = unsafe { GetCursorPos(&mut pt) };
                        drop(st);
                        let hmenu = unsafe { GetSystemMenu(target, false) };
                        if !hmenu.is_invalid() {
                            let cmd = unsafe {
                                TrackPopupMenu(
                                    hmenu,
                                    TPM_RIGHTBUTTON | TPM_RETURNCMD,
                                    pt.x,
                                    pt.y,
                                    None,
                                    target,
                                    None,
                                )
                            };
                            if cmd.0 > 0 {
                                let _ = unsafe {
                                    PostMessageW(
                                        Some(target),
                                        WM_SYSCOMMAND,
                                        WPARAM(cmd.0 as usize),
                                        LPARAM(0),
                                    )
                                };
                            }
                        }
                    }
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }));

        match result {
            Ok(lr) => lr,
            Err(_) => {
                let target = unsafe { &*state_ptr }
                    .try_borrow()
                    .map(|s| s.target_hwnd)
                    .unwrap_or_default();
                if !target.is_invalid() {
                    detach_window_cleanly(target, state_ptr, Some(FAULT_PANIC_CAUGHT));
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}
