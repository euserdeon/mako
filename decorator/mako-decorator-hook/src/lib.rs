//! Isolated, panic-free Win32 titlebar decorator DLL (`mako_decorator_hook.dll`).
//!
//! Architecture & safety guarantees:
//! - Loaded ONLY into windows pre-approved by `mako-decorator.exe`'s 7-layer external safety gate
//!   via targeted per-thread `SetWindowsHookExW(WH_CALLWNDPROC, ..., target_tid)` (never global!).
//! - Uses Comctl32 `SetWindowSubclass` / `RemoveWindowSubclass` / `DefSubclassProc` so subclass
//!   removal is order-independent and never corrupts third-party `GWLP_WNDPROC` chains.
//! - Keeps the target window's `WM_NCCALCSIZE` and DWM frame (`DWMWCP_ROUND`, shadows, Aero Snap)
//!   100% untouched; synchronizes a lightweight owned layered titlebar band (`MakoDecoratorBand`)
//!   on the exact same UI thread (zero drag lag, zero `HMENU` breakage).
//! - Renders standardized macOS traffic lights via `mako-chrome` (pixel-identical to Mako Finder).
//! - Panic-free by construction (`deny(unwrap_used, expect_used, indexing_slicing, panic)`) and
//!   wrapped in `catch_unwind` at every FFI entrypoint (compiled with `--profile release-dll` /
//!   `panic = "unwind"`). Any fault detaches ONLY that HWND, restores the native Windows frame,
//!   and notifies `mako-decorator.exe` to quarantine the app.
//! - Monitors `mako-decorator.exe` via a 0.00% CPU kernel wait (`WaitForMultipleObjects`): if the
//!   host exits or crashes, every attached HWND auto-detaches and the DLL safely unloads itself
//!   via `FreeLibraryAndExitThread`.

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

    use mako_chrome::{
        ChromeAction, ChromeClipRect, ChromeRect, ChromeThemeMode, TrafficLightMetrics,
        TrafficLightPalette, TrafficLightRasterCache, TrafficLightSide, TrafficLightsLayout,
        WindowCapabilities, WindowChromeState, fill_rounded_top_bar_bgra, render_traffic_lights,
    };
    use windows::Win32::Foundation::{
        COLORREF, CloseHandle, HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_SWISS, FW_SEMIBOLD, HBITMAP, HDC, HFONT,
        HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, OUT_DEFAULT_PRECIS,
        RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT, GetMonitorInfoW,
    };
    use windows::Win32::System::LibraryLoader::{
        FreeLibraryAndExitThread, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
        WaitForMultipleObjects,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
        VK_MENU,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_DBLCLKS, CWPSTRUCT, CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
        GWL_STYLE, GWLP_USERDATA, GetCursorPos, GetSystemMenu, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, HTCAPTION, HTCLIENT, HTTRANSPARENT, IDC_ARROW,
        IsIconic, IsWindow, IsWindowVisible, IsZoomed, LoadCursorW, PostMessageW, RegisterClassExW,
        RegisterWindowMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXFRAME,
        SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYFRAME, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
        SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, ULW_ALPHA, UpdateLayeredWindow,
        WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOVE,
        WM_NCACTIVATE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SETTEXT,
        WM_SIZE, WM_SYSCOMMAND, WM_THEMECHANGED, WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_CLIPSIBLINGS,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
        WS_POPUP, WS_THICKFRAME,
    };
    use windows::core::{BOOL, PCWSTR, w};

    const SUBCLASS_ID: usize = 0x4D41_4B4F; // "MAKO"
    const WM_MOUSELEAVE: u32 = 0x02A3;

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
            // SAFETY: Both handles are valid synchronization objects owned by this thread.
            let waited = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            // `WAIT_OBJECT_0 + 1` means `host_proc` terminated while windows may still be attached!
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
                // Wait briefly for UI threads to process `WM_MAKO_DETACH` and signal `stop_ev`.
                let _ = unsafe { WaitForMultipleObjects(&[stop_ev], false, 750) };
            }
        } else {
            let _ = unsafe { WaitForMultipleObjects(&[stop_ev], false, INFINITE) };
        }

        // Cleanup handles before unloading the DLL.
        STOP_EVENT.store(0, Ordering::Release);
        unsafe {
            let _ = CloseHandle(stop_ev);
            if let Some(hp) = host_h {
                let _ = CloseHandle(hp);
            }
        }

        // Small grace period so the final `RemoveWindowSubclass` call finishes unwinding off the UI stack.
        std::thread::sleep(std::time::Duration::from_millis(30));

        if ACTIVE_COUNT.load(Ordering::Acquire) == 0 && mod_raw != 0 {
            let hmod = HMODULE(mod_raw as *mut c_void);
            // SAFETY: Atomically decrements our self-pin refcount and exits this thread without
            // returning to any instruction inside the unmapped DLL image.
            unsafe { FreeLibraryAndExitThread(hmod, 0) };
        }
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
            // SAFETY: `self.bits` points to `width * height` valid 32-bit pixels owned by `self.bitmap`.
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
            let px = -((12.5 * scale.clamp(0.75, 4.0)).round() as i32);
            let font = unsafe {
                CreateFontW(
                    px,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD.0 as i32,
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

    struct DecoratedWindowState {
        target_hwnd: HWND,
        band_hwnd: HWND,
        host_notify_hwnd: HWND,
        flags: u32,
        chrome: WindowChromeState,
        tl_layout: TrafficLightsLayout,
        raster_cache: TrafficLightRasterCache,
        dib: Option<BandDib>,
        font: Option<BandFont>,
        band_rect: RECT,
        dpi_scale: f32,
        tracking_leave: bool,
        detaching: bool,
    }

    impl DecoratedWindowState {
        fn resolved_dark_mode(&self) -> bool {
            let default_dark = (self.flags & FLAG_DARK_MODE) != 0;
            if (self.flags & FLAG_SYNC_THEME) != 0 {
                let mut val: BOOL = BOOL(0);
                let ok = unsafe {
                    DwmGetWindowAttribute(
                        self.target_hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        (&mut val as *mut BOOL).cast::<c_void>(),
                        std::mem::size_of::<BOOL>() as u32,
                    )
                }
                .is_ok();
                if ok && val.as_bool() {
                    return true;
                }
            }
            default_dark
        }

        fn side(&self) -> TrafficLightSide {
            if (self.flags & FLAG_RIGHT_SIDE) != 0 {
                TrafficLightSide::Right
            } else {
                TrafficLightSide::Left
            }
        }

        fn query_capabilities(hwnd: HWND) -> WindowCapabilities {
            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
            WindowCapabilities {
                closable: true,
                minimizable: (style & WS_MINIMIZEBOX.0) != 0,
                maximizable: (style & WS_MAXIMIZEBOX.0) != 0,
                resizable: (style & WS_THICKFRAME.0) != 0,
            }
        }

        fn compute_band_geometry(&self) -> Option<(RECT, f32, bool)> {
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

            // Detect fullscreen transition dynamically and hide band immediately!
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

            // Use `DWMWA_EXTENDED_FRAME_BOUNDS` so the band aligns cleanly with the visible frame
            // (excluding Win10/11's invisible 7px shadow gutter).
            let mut vis_rc = win_rc;
            let _ = unsafe {
                DwmGetWindowAttribute(
                    self.target_hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut vis_rc as *mut RECT).cast::<c_void>(),
                    std::mem::size_of::<RECT>() as u32,
                )
            };

            let left = if maximized {
                let bx = unsafe {
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.left + bx).max(vis_rc.left)
            } else {
                vis_rc.left
            };
            let right = if maximized {
                let bx = unsafe {
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.right - bx).min(vis_rc.right)
            } else {
                vis_rc.right
            };
            let top = if maximized {
                let by = unsafe {
                    GetSystemMetricsForDpi(SM_CYFRAME, dpi_eff)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
                };
                (win_rc.top + by).max(vis_rc.top)
            } else {
                vis_rc.top
            };

            // Measure exact caption bar height from DWM caption button bounds (with DPI metric fallback).
            let mut cap_bounds = RECT::default();
            let cap_h_from_dwm = unsafe {
                DwmGetWindowAttribute(
                    self.target_hwnd,
                    DWMWA_CAPTION_BUTTON_BOUNDS,
                    (&mut cap_bounds as *mut RECT).cast::<c_void>(),
                    std::mem::size_of::<RECT>() as u32,
                )
            }
            .ok()
            .and_then(|()| {
                let h = cap_bounds.bottom;
                if h >= (22.0 * scale) as i32 && h <= (64.0 * scale) as i32 {
                    Some(h)
                } else {
                    None
                }
            });

            let fallback_h = unsafe {
                GetSystemMetricsForDpi(SM_CYCAPTION, dpi_eff)
                    + GetSystemMetricsForDpi(SM_CYFRAME, dpi_eff)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi_eff)
            }
            .max((30.0 * scale).round() as i32);

            let caption_h = cap_h_from_dwm.unwrap_or(fallback_h);
            let width = right - left;
            if width < 120 || caption_h < 20 {
                return None;
            }

            Some((
                RECT {
                    left,
                    top,
                    right,
                    bottom: top + caption_h,
                },
                scale,
                maximized,
            ))
        }

        fn sync_and_paint(&mut self) -> Result<(), ()> {
            let Some((rect, scale, maximized)) = self.compute_band_geometry() else {
                let _ = unsafe { ShowWindow(self.band_hwnd, SW_HIDE) };
                return Ok(());
            };

            self.band_rect = rect;
            self.dpi_scale = scale;
            self.chrome.on_maximized_changed(maximized);
            self.chrome.capabilities = Self::query_capabilities(self.target_hwnd);

            let w = (rect.right - rect.left).max(1) as u32;
            let h = (rect.bottom - rect.top).max(1) as u32;
            self.tl_layout = TrafficLightsLayout::compute_centered_in_band(
                ChromeRect::new(0.0, 0.0, w as f32, h as f32),
                self.side(),
                12.0,
                scale,
                TrafficLightMetrics::MACOS_STANDARD,
            );

            self.paint_band(w, h, rect.left, rect.top, maximized)?;

            let _ = unsafe {
                SetWindowPos(
                    self.band_hwnd,
                    None,
                    rect.left,
                    rect.top,
                    w as i32,
                    h as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
            let _ = unsafe { ShowWindow(self.band_hwnd, SW_SHOWNA) };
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
            let dark = self.resolved_dark_mode();
            let scale = self.dpi_scale;
            let focused = self.chrome.focused;

            let (bg_argb, hairline_argb, text_colorref) = match (dark, focused) {
                (true, true) => (0xFF_202026, 0x20_FFFFFF, COLORREF(0x00_EFEFF5)),
                (true, false) => (0xFF_26262C, 0x16_FFFFFF, COLORREF(0x00_9B9BA6)),
                (false, true) => (0xFF_F3F4F8, 0x1A_000000, COLORREF(0x00_1D1D22)),
                (false, false) => (0xFF_EAEBF0, 0x14_000000, COLORREF(0x00_727580)),
            };
            let corner_r = if maximized { 0.0 } else { (8.0 * scale).round() };

            // Ensure cached GDI font matches current DPI
            let desired_font_px = -((12.5 * scale.clamp(0.75, 4.0)).round() as i32);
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
                fill_rounded_top_bar_bgra(
                    pixels,
                    w as usize,
                    h as usize,
                    corner_r,
                    bg_argb,
                    hairline_argb,
                );

                let palette = TrafficLightPalette::for_mode(if dark {
                    ChromeThemeMode::Dark
                } else {
                    ChromeThemeMode::Light
                });
                render_traffic_lights(
                    pixels,
                    w as usize,
                    h as usize,
                    ChromeClipRect::from_size(w as usize, h as usize),
                    &self.tl_layout,
                    &self.chrome,
                    &palette,
                    &mut self.raster_cache,
                );
            }

            // Draw centered window title inside the safe opaque interior strip between traffic lights
            // and symmetric right margin, then restore alpha = 0xFF on pixels touched by GDI.
            let title_margin = (86.0 * scale).round() as i32;
            let text_left = title_margin.min((w as i32) / 3);
            let text_right = (w as i32 - title_margin).max(text_left);
            let text_top = 2i32.min(h as i32);
            let text_bottom = (h as i32 - 2).max(text_top);

            if text_right - text_left > 24 && text_bottom - text_top > 8 {
                let len = unsafe { GetWindowTextLengthW(self.target_hwnd) };
                if len > 0 {
                    let cap = (len as usize).min(256);
                    let mut buf = vec![0u16; cap + 1];
                    let copied = unsafe { GetWindowTextW(self.target_hwnd, &mut buf) };
                    if copied > 0 {
                        let text_slice = buf.get_mut(..(copied as usize));
                        if let Some(slice) = text_slice {
                            let mut text_rc = RECT {
                                left: text_left,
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
                                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                                );
                                if let Some(prev) = old_font
                                    && !prev.is_invalid()
                                {
                                    let _ = SelectObject(mem_dc, prev);
                                }
                            }

                            // Restore opaque alpha byte (`0xFF`) in the interior text rect because
                            // GDI `DrawTextW` clears alpha to `0x00` on rendered glyphs.
                            if let Some(pixels) = dib.pixels_mut() {
                                let stride = w as usize;
                                let x0 = (text_left.max(0) as usize).min(stride);
                                let x1 = (text_right.max(0) as usize).min(stride);
                                let y0 = (text_top.max(0) as usize).min(h as usize);
                                let y1 = (text_bottom.max(0) as usize).min(h as usize);
                                for y in y0..y1 {
                                    let row_start = y * stride;
                                    if let Some(row) = pixels.get_mut(row_start + x0..row_start + x1) {
                                        for px in row {
                                            *px |= 0xFF00_0000;
                                        }
                                    }
                                }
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
        // Prevent double-attach on the same HWND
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
        let state = Box::new(RefCell::new(DecoratedWindowState {
            target_hwnd: target,
            band_hwnd,
            host_notify_hwnd: host_notify,
            flags,
            chrome: WindowChromeState::new(caps),
            tl_layout: TrafficLightsLayout::default(),
            raster_cache: TrafficLightRasterCache::new(),
            dib: None,
            font: None,
            band_rect: RECT::default(),
            dpi_scale: 1.0,
            tracking_leave: false,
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

        // Initial paint; if anything fails, immediately trip circuit-breaker and restore native frame.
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

        // 1. Detach Comctl32 subclass first (order-independent & safe for other subclasses).
        let _ = unsafe { RemoveWindowSubclass(target, Some(chrome_subclass_proc), SUBCLASS_ID) };

        // 2. Clear Band userdata and destroy the owned band window.
        if !band_hwnd.is_invalid() && unsafe { IsWindow(Some(band_hwnd)) }.as_bool() {
            unsafe { SetWindowLongPtrW(band_hwnd, GWLP_USERDATA, 0) };
            let _ = unsafe { DestroyWindow(band_hwnd) };
        }

        // 3. Free state allocation.
        unsafe { drop(Box::from_raw(state_ptr)) };

        // 4. Ask Windows to repaint the intact native frame immediately.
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

        // 5. Notify host (fault quarantine vs normal detach) and decrement active refcount.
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
                // SAFETY: Valid `CWPSTRUCT` pointer supplied by Windows `WH_CALLWNDPROC`.
                let cwp = unsafe { &*(lparam.0 as *const CWPSTRUCT) };
                if cwp.message == msgs().attach {
                    let host_pid = (cwp.wParam.0 & 0xFFFF_FFFF) as u32;
                    let flags = ((cwp.wParam.0 >> 32) & 0xFFFF_FFFF) as u32;
                    let host_notify = HWND(cwp.lParam.0 as *mut c_void);
                    attach_target_window(cwp.hwnd, host_pid, flags, host_notify);
                }
            }
        }));
        // SAFETY: Always chains to the next hook in the thread chain.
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

        // Forward to original window procedure first for layout/state messages so metrics are fresh.
        let def_res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };

        let handled = catch_unwind(AssertUnwindSafe(|| {
            if state_ptr.is_null() {
                return;
            }
            let cell = unsafe { &*state_ptr };
            match msg {
                WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE | WM_SETTEXT | WM_DPICHANGED
                | WM_THEMECHANGED => {
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                        && st.sync_and_paint().is_err()
                    {
                        drop(st);
                        detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
                    }
                }
                WM_NCACTIVATE => {
                    let active = wparam.0 != 0;
                    if let Ok(mut st) = cell.try_borrow_mut()
                        && !st.detaching
                        && st.chrome.on_focus_changed(active)
                        && st.sync_and_paint().is_err()
                    {
                        drop(st);
                        detach_window_cleanly(hwnd, state_ptr, Some(FAULT_RENDER_FAILED));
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
                WM_NCHITTEST => {
                    // Pass top resize edge straight through to the underlying native window frame!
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
                        let w = (st.band_rect.right - st.band_rect.left).max(1) as u32;
                        let h = (st.band_rect.bottom - st.band_rect.top).max(1) as u32;
                        let sx = st.band_rect.left;
                        let sy = st.band_rect.top;
                        let max = st.chrome.maximized;
                        let _ = st.paint_band(w, h, sx, sy, max);
                    }
                    LRESULT(0)
                }
                WM_MOUSELEAVE => {
                    st.tracking_leave = false;
                    if st.chrome.on_pointer_leave() {
                        let w = (st.band_rect.right - st.band_rect.left).max(1) as u32;
                        let h = (st.band_rect.bottom - st.band_rect.top).max(1) as u32;
                        let sx = st.band_rect.left;
                        let sy = st.band_rect.top;
                        let max = st.chrome.maximized;
                        let _ = st.paint_band(w, h, sx, sy, max);
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDOWN => {
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    let tl = st.tl_layout;
                    if tl.hit_button(x, y).is_some() {
                        unsafe { SetCapture(hwnd) };
                        if st.chrome.on_pointer_down(&tl, x, y) {
                            let w = (st.band_rect.right - st.band_rect.left).max(1) as u32;
                            let h = (st.band_rect.bottom - st.band_rect.top).max(1) as u32;
                            let sx = st.band_rect.left;
                            let sy = st.band_rect.top;
                            let max = st.chrome.maximized;
                            let _ = st.paint_band(w, h, sx, sy, max);
                        }
                    } else {
                        // Native Windows drag & Aero Snap forwarding!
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
                        let w = (st.band_rect.right - st.band_rect.left).max(1) as u32;
                        let h = (st.band_rect.bottom - st.band_rect.top).max(1) as u32;
                        let sx = st.band_rect.left;
                        let sy = st.band_rect.top;
                        let max = st.chrome.maximized;
                        let _ = st.paint_band(w, h, sx, sy, max);
                    }
                    if let Some(action) = upd.action {
                        st.dispatch_action(action);
                    }
                    LRESULT(0)
                }
                WM_LBUTTONDBLCLK => {
                    let x = lo_i16(lparam.0);
                    let y = hi_i16(lparam.0);
                    if st.tl_layout.hit_button(x, y).is_none() && st.chrome.capabilities.maximizable {
                        st.dispatch_action(ChromeAction::ToggleMaximize);
                    }
                    LRESULT(0)
                }
                WM_RBUTTONUP => {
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
                // Retrieve target HWND safely if possible and trip circuit-breaker.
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
