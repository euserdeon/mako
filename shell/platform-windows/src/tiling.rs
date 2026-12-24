//! Global window tiling shortcuts, DWM-frame-compensated snapping, and Liquid Glass snap preview.
//!
//! - Global `Ctrl+Alt+...` / `Ctrl+Alt+Shift+...` hotkeys are owned by `TilingHotkeysGuard`
//!   (RAII `RegisterHotKey` / `UnregisterHotKey`, zero polling at idle).
//! - Snapping compensates for Windows 11's invisible DWM resize borders via
//!   `DWMWA_EXTENDED_FRAME_BOUNDS` so windows align flush against monitor edges and gaps.
//! - After each snap, a brief click-through, non-activating (`WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`,
//!   `WDA_NONE`) Liquid Glass highlight flashes the target tile and destroys itself cleanly for
//!   0% GPU/CPU usage at idle.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use shell_core::{
    DockTheme, ScreenRect, TileAction, TileHistory, WindowId, compute_cross_monitor_rect,
    compute_tile_rect,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey, VK_BACK, VK_C, VK_D, VK_DOWN, VK_E, VK_F, VK_G, VK_I, VK_J, VK_K, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_T, VK_U, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GWL_STYLE,
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    HWND_TOPMOST, IsIconic, IsWindowVisible, IsZoomed, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW,
    SW_MAXIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW, WS_CHILD,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MAXIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};
use windows::core::w;

use crate::dpi::{MonitorEntry, all_monitors_metrics};
use crate::gdi_dib::DibSurface;
use crate::glass_menu::{HighResTimer, primary_refresh_period};
use crate::menu_bar_icons::sd_rounded_box;

/// Base Win32 hotkey ID for Mako's global window-tiling shortcuts (`0x4D60..0x4D72`).
pub const TILING_HOTKEY_BASE: i32 = 0x4D60;

/// Maps a Win32 `WM_HOTKEY` identifier back to its [`TileAction`], if it belongs to Mako tiling.
pub const fn tile_action_from_hotkey_id(id: i32) -> Option<TileAction> {
    if id < TILING_HOTKEY_BASE {
        return None;
    }
    let offset = (id - TILING_HOTKEY_BASE) as usize;
    TileAction::from_hotkey_offset(offset)
}

/// The key that tiles a window so, held down with Ctrl and Alt.
#[cfg(test)]
pub(crate) fn key_of(action: TileAction) -> windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY {
    windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(binding_for_action(action).1 as u16)
}

fn binding_for_action(action: TileAction) -> (HOT_KEY_MODIFIERS, u32) {
    let base = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    let shift = base | MOD_SHIFT;
    let vk = match action {
        TileAction::LeftHalf => return (base, u32::from(VK_LEFT.0)),
        TileAction::RightHalf => return (base, u32::from(VK_RIGHT.0)),
        TileAction::TopHalf => return (base, u32::from(VK_UP.0)),
        TileAction::BottomHalf => return (base, u32::from(VK_DOWN.0)),
        TileAction::LeftThird => VK_D,
        TileAction::CenterThird => VK_F,
        TileAction::RightThird => VK_G,
        TileAction::LeftTwoThirds => VK_E,
        TileAction::RightTwoThirds => VK_T,
        TileAction::TopLeft => VK_U,
        TileAction::TopRight => VK_I,
        TileAction::BottomLeft => VK_J,
        TileAction::BottomRight => VK_K,
        TileAction::Center => VK_C,
        TileAction::Maximize => VK_RETURN,
        TileAction::Restore => VK_BACK,
        TileAction::MoveNextMonitor => return (shift, u32::from(VK_RIGHT.0)),
        TileAction::MovePrevMonitor => return (shift, u32::from(VK_LEFT.0)),
    };
    (base, u32::from(vk.0))
}

/// RAII guard owning Mako's global `Ctrl+Alt+...` window-tiling hotkeys on the main Dock window.
///
/// Conflicts on individual shortcuts (e.g. another app holding `Ctrl+Alt+Left`) are skipped
/// gracefully so all remaining tiling shortcuts keep working.
pub struct TilingHotkeysGuard {
    hwnd: HWND,
    registered_ids: Vec<i32>,
}

impl TilingHotkeysGuard {
    pub fn register(hwnd: HWND) -> Self {
        let mut registered_ids = Vec::with_capacity(TileAction::ALL.len());
        for action in TileAction::ALL {
            let id = TILING_HOTKEY_BASE + action.hotkey_offset() as i32;
            let (mods, vk) = binding_for_action(action);
            // SAFETY: `hwnd` is a valid top-level window owned by the current thread.
            if unsafe { RegisterHotKey(Some(hwnd), id, mods, vk) }.is_ok() {
                registered_ids.push(id);
            }
        }
        Self {
            hwnd,
            registered_ids,
        }
    }

    pub fn registered_count(&self) -> usize {
        self.registered_ids.len()
    }
}

impl Drop for TilingHotkeysGuard {
    fn drop(&mut self) {
        for id in self.registered_ids.drain(..) {
            // SAFETY: Unregisters the exact hotkey id registered on `self.hwnd`.
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
        }
    }
}

/// Compensates `target_visible` for Windows 11's invisible DWM frame borders by expanding the
/// outer `SetWindowPos` rectangle by the exact difference between `outer_rect` (`GetWindowRect`)
/// and `visible_rect` (`DWMWA_EXTENDED_FRAME_BOUNDS`).
pub(crate) fn compensate_dwm_frame_rect(
    target_visible: ScreenRect,
    outer_rect: ScreenRect,
    visible_rect: ScreenRect,
) -> ScreenRect {
    let pad_left = (visible_rect.x - outer_rect.x).clamp(0, 32);
    let pad_top = (visible_rect.y - outer_rect.y).clamp(0, 32);
    let pad_right = (outer_rect.right() - visible_rect.right()).clamp(0, 32);
    let pad_bottom = (outer_rect.bottom() - visible_rect.bottom()).clamp(0, 32);
    ScreenRect::new(
        target_visible.x - pad_left,
        target_visible.y - pad_top,
        (target_visible.width + pad_left + pad_right).max(160),
        (target_visible.height + pad_top + pad_bottom).max(120),
    )
}

fn rect_to_screen(r: RECT) -> ScreenRect {
    ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

fn query_window_rects(hwnd: HWND) -> Option<(ScreenRect, ScreenRect)> {
    let mut outer = RECT::default();
    // SAFETY: `GetWindowRect` writes to stack local `outer`.
    unsafe { GetWindowRect(hwnd, &mut outer) }.ok()?;
    let outer_sr = rect_to_screen(outer);

    let mut visible = RECT::default();
    // SAFETY: Queries `DWMWA_EXTENDED_FRAME_BOUNDS` into a valid `RECT`.
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut visible as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let visible_sr = if dwm_ok && visible.right > visible.left && visible.bottom > visible.top {
        rect_to_screen(visible)
    } else {
        outer_sr
    };
    Some((outer_sr, visible_sr))
}

fn is_tileable_window(hwnd: HWND, shell_pid: u32) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: Read-only window property queries.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == shell_pid {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (style & WS_CHILD.0) != 0 {
            return false;
        }
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }
        // Only snap normal resizable/maximizable application windows.
        if (style & (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0)) == 0 {
            return false;
        }
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class_buf);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "MakoDesktopWindow"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }
    }
    true
}

/// Applies `action` to the current foreground application window, returning the visible target
/// rectangle for the Liquid Glass snap preview overlay.
pub fn execute_tile_action(
    action: TileAction,
    monitors: &[MonitorEntry],
    history: &mut TileHistory,
    shell_pid: u32,
) -> Option<ScreenRect> {
    if monitors.is_empty() {
        return None;
    }
    // SAFETY: Queries current foreground window handle.
    let hwnd = unsafe { GetForegroundWindow() };
    if !is_tileable_window(hwnd, shell_pid) {
        return None;
    }
    let (outer_rect, visible_rect) = query_window_rects(hwnd)?;
    let wid = WindowId(hwnd.0 as usize as u64);

    // Order monitors left-to-right (then top-to-bottom) for predictable Next/Prev monitor moves.
    let mut ordered: Vec<&MonitorEntry> = monitors.iter().collect();
    ordered.sort_by_key(|m| (m.metrics.work_area.x, m.metrics.work_area.y));

    // SAFETY: Pure query for the monitor containing `hwnd`.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let cur_idx = ordered
        .iter()
        .position(|m| m.hmon_raw == hmon.0 as isize)
        .unwrap_or(0);
    let cur_mon = ordered[cur_idx];
    let work_area = cur_mon.metrics.work_area;
    let is_zoomed = unsafe { IsZoomed(hwnd) }.as_bool();

    match action {
        TileAction::Restore => {
            if is_zoomed {
                // SAFETY: Restores a maximized top-level app window.
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            if let Some(prev) = history.take_restore(wid) {
                let (outer_now, vis_now) = query_window_rects(hwnd).unwrap_or((outer_rect, visible_rect));
                let pos = compensate_dwm_frame_rect(prev, outer_now, vis_now);
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        pos.x,
                        pos.y,
                        pos.width,
                        pos.height,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                Some(prev)
            } else if is_zoomed {
                query_window_rects(hwnd).map(|(_, vis)| vis)
            } else {
                None
            }
        }
        TileAction::Maximize => {
            if !is_zoomed {
                history.record_before_tile(wid, visible_rect);
            }
            // SAFETY: Maximizes the foreground app window cleanly inside its work area.
            let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
            Some(work_area)
        }
        TileAction::MoveNextMonitor | TileAction::MovePrevMonitor => {
            if ordered.len() < 2 {
                return None;
            }
            let next_idx = if action == TileAction::MoveNextMonitor {
                (cur_idx + 1) % ordered.len()
            } else {
                (cur_idx + ordered.len() - 1) % ordered.len()
            };
            let dest_work = ordered[next_idx].metrics.work_area;
            if is_zoomed {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            } else {
                history.record_before_tile(wid, visible_rect);
            }
            let (outer_now, vis_now) =
                query_window_rects(hwnd).unwrap_or((outer_rect, visible_rect));
            let target = compute_cross_monitor_rect(vis_now, work_area, dest_work);
            let pos = compensate_dwm_frame_rect(target, outer_now, vis_now);
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    pos.x,
                    pos.y,
                    pos.width,
                    pos.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            if is_zoomed {
                let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
                Some(dest_work)
            } else {
                Some(target)
            }
        }
        _ => {
            if !is_zoomed {
                history.record_before_tile(wid, visible_rect);
            } else {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            let (outer_now, vis_now) =
                query_window_rects(hwnd).unwrap_or((outer_rect, visible_rect));
            let gap_px = (8.0 * cur_mon.metrics.dpi_scale.clamp(1.0, 2.5)).round() as i32;
            let target = compute_tile_rect(action, work_area, vis_now, gap_px);
            let pos = compensate_dwm_frame_rect(target, outer_now, vis_now);
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    pos.x,
                    pos.y,
                    pos.width,
                    pos.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            Some(target)
        }
    }
}

// ---------------------------------------------------------------------------
// Brief Liquid Glass tile-snap preview overlay (0% GPU/CPU at idle)
// ---------------------------------------------------------------------------

static PREVIEW_GEN: AtomicU64 = AtomicU64::new(0);

/// Shows a brief, click-through, non-activating Liquid Glass highlight outlining `target`,
/// then destroys the temporary overlay window and exits its thread (0% idle cost).
pub fn show_tile_preview(target: ScreenRect, theme: &DockTheme) {
    if target.width < 64 || target.height < 64 {
        return;
    }
    let generation = PREVIEW_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let is_dark = theme.mode.is_dark();
    let accent = theme.accent;
    let cx = target.x + target.width / 2;
    let cy = target.y + target.height / 2;
    let dpi_scale = all_monitors_metrics()
        .into_iter()
        .find(|m| {
            let r = m.metrics.screen_rect;
            cx >= r.x && cx < r.x + r.width && cy >= r.y && cy < r.y + r.height
        })
        .map_or(1.0, |m| m.metrics.dpi_scale.clamp(1.0, 3.0));
    let _ = std::thread::Builder::new()
        .name("mako-tile-preview".to_string())
        .spawn(move || {
            run_preview_overlay(target, dpi_scale, is_dark, accent, generation);
        });
}

unsafe extern "system" fn preview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_preview_class() -> bool {
    use std::sync::OnceLock;
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| {
        let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(preview_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("MakoTilePreviewClass"),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) != 0 }
    })
}

pub(crate) fn draw_tile_preview_frame(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    dpi_scale: f32,
    is_dark: bool,
    accent: shell_core::AccentColor,
) {
    let s = dpi_scale.clamp(1.0, 3.0);
    let wf = w as f32;
    let hf = h as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let inset = (2.0 * s).round();
    let hw = (wf * 0.5 - inset).max(1.0);
    let hh = (hf * 0.5 - inset).max(1.0);
    let radius = (14.0 * s).min(hw).min(hh);
    let border_w = (2.0 * s).max(1.5);

    let accent_rgb = if accent == shell_core::AccentColor::Multicolor {
        if is_dark {
            (130.0f32, 185.0f32, 255.0f32)
        } else {
            (28.0f32, 126.0f32, 255.0f32)
        }
    } else {
        let rgb = accent.rgb();
        (
            ((rgb >> 16) & 255) as f32,
            ((rgb >> 8) & 255) as f32,
            (rgb & 255) as f32,
        )
    };

    let (fill_r, fill_g, fill_b, fill_a) = if is_dark {
        (
            (accent_rgb.0 * 0.45 + 215.0 * 0.55),
            (accent_rgb.1 * 0.45 + 225.0 * 0.55),
            (accent_rgb.2 * 0.45 + 245.0 * 0.55),
            0.14f32,
        )
    } else {
        (
            (accent_rgb.0 * 0.35 + 255.0 * 0.65),
            (accent_rgb.1 * 0.35 + 255.0 * 0.65),
            (accent_rgb.2 * 0.35 + 255.0 * 0.65),
            0.18f32,
        )
    };

    let (rim_r, rim_g, rim_b, rim_a) = if is_dark {
        (
            (accent_rgb.0 * 0.45 + 255.0 * 0.55),
            (accent_rgb.1 * 0.45 + 255.0 * 0.55),
            (accent_rgb.2 * 0.45 + 255.0 * 0.55),
            0.78f32,
        )
    } else {
        (
            (accent_rgb.0 * 0.55 + 255.0 * 0.45),
            (accent_rgb.1 * 0.55 + 255.0 * 0.45),
            (accent_rgb.2 * 0.55 + 255.0 * 0.45),
            0.72f32,
        )
    };

    // Fast path: fill interior flat and only evaluate SDF near the perimeter band.
    let band = (radius + border_w + 4.0).ceil() as usize;
    let pack = |r: f32, g: f32, b: f32, a: f32| -> u32 {
        let a_clamped = a.clamp(0.0, 1.0);
        let a8 = (a_clamped * 255.0).round() as u32;
        let r8 = (r.clamp(0.0, 255.0) * a_clamped).round() as u32;
        let g8 = (g.clamp(0.0, 255.0) * a_clamped).round() as u32;
        let b8 = (b.clamp(0.0, 255.0) * a_clamped).round() as u32;
        (a8 << 24) | (r8 << 16) | (g8 << 8) | b8
    };
    let interior_px = pack(fill_r, fill_g, fill_b, fill_a);

    for py in 0..h {
        let row = &mut pixels[py * w..(py + 1) * w];
        let in_y_mid = py >= band && py + band < h;
        if in_y_mid && band * 2 < w {
            row[band..w - band].fill(interior_px);
        }
        let dy = py as f32 + 0.5 - cy;
        let top_sheen = (1.0 - (py as f32 / (hf * 0.25)).clamp(0.0, 1.0)) * 0.08;
        let mut eval_px = |px: usize| {
            let dx = px as f32 + 0.5 - cx;
            let d = sd_rounded_box(dx, dy, hw, hh, radius);
            let outer_cov = (0.5 - d).clamp(0.0, 1.0);
            if outer_cov <= 0.0 {
                row[px] = 0;
                return;
            }
            // Crisp luminous glass rim along the inside edge of the rounded rect.
            let rim_factor = ((d + border_w) / border_w).clamp(0.0, 1.0);
            let a = (fill_a + top_sheen) * (1.0 - rim_factor) + rim_a * rim_factor;
            let r = fill_r * (1.0 - rim_factor) + rim_r * rim_factor;
            let g = fill_g * (1.0 - rim_factor) + rim_g * rim_factor;
            let b = fill_b * (1.0 - rim_factor) + rim_b * rim_factor;
            row[px] = pack(r, g, b, a * outer_cov);
        };
        if in_y_mid && band * 2 < w {
            for px in 0..band {
                eval_px(px);
            }
            for px in (w - band)..w {
                eval_px(px);
            }
        } else {
            for px in 0..w {
                eval_px(px);
            }
        }
    }
}

fn run_preview_overlay(
    target: ScreenRect,
    dpi_scale: f32,
    is_dark: bool,
    accent: shell_core::AccentColor,
    generation: u64,
) {
    if !ensure_preview_class() {
        return;
    }
    let w = target.width.max(1) as u32;
    let h = target.height.max(1) as u32;
    let Ok(mut dib) = DibSurface::new(w, h) else {
        return;
    };
    draw_tile_preview_frame(
        dib.pixels_mut(),
        w as usize,
        h as usize,
        dpi_scale,
        is_dark,
        accent,
    );

    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let ex_style =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    // SAFETY: Creates a temporary click-through, non-activating (`WDA_NONE`) layered overlay.
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            ex_style,
            w!("MakoTilePreviewClass"),
            w!("Mako Tile Preview"),
            WS_POPUP,
            target.x,
            target.y,
            target.width,
            target.height,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }) else {
        return;
    };

    let dst = POINT {
        x: target.x,
        y: target.y,
    };
    let size = SIZE {
        cx: target.width,
        cy: target.height,
    };
    let src = POINT { x: 0, y: 0 };

    let start = Instant::now();
    let fade_in = 0.055f32;
    let hold = 0.045f32;
    let fade_out = 0.220f32;
    let total = fade_in + hold + fade_out;

    // SAFETY: Shows the layered overlay without activating or stealing focus.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            target.x,
            target.y,
            target.width,
            target.height,
            SWP_NOACTIVATE,
        )
    };

    let frames = HighResTimer::new();
    let period = primary_refresh_period();

    loop {
        if PREVIEW_GEN.load(Ordering::Acquire) != generation {
            break;
        }
        let elapsed = start.elapsed().as_secs_f32();
        if elapsed >= total {
            break;
        }
        let opacity = if elapsed < fade_in {
            let t = (elapsed / fade_in).clamp(0.0, 1.0);
            1.0 - (1.0 - t) * (1.0 - t)
        } else if elapsed < fade_in + hold {
            1.0
        } else {
            let t = ((elapsed - fade_in - hold) / fade_out).clamp(0.0, 1.0);
            let ease = 1.0 - t;
            ease * ease
        };
        let alpha = (opacity * 255.0).round().clamp(0.0, 255.0) as u8;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: Presents our pre-rendered BGRA DIB with per-frame `SourceConstantAlpha`.
        let _ = unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(dib.mem_dc()),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        }
        let wait_handle = frames.as_ref().and_then(|timer| timer.arm(period));
        let handle_buf = [wait_handle.unwrap_or_default()];
        let handles = if wait_handle.is_some() {
            &handle_buf[..]
        } else {
            &[]
        };
        let timeout = if handles.is_empty() {
            period.as_millis().max(1) as u32
        } else {
            INFINITE
        };
        // SAFETY: Paces the snap preview to the display refresh period without busy-sleeping.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
    }

    // SAFETY: Destroys the temporary preview window before exiting the worker thread (0% idle).
    let _ = unsafe { DestroyWindow(hwnd) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_ids_round_trip_all_tile_actions() {
        for action in TileAction::ALL {
            let id = TILING_HOTKEY_BASE + action.hotkey_offset() as i32;
            assert_eq!(tile_action_from_hotkey_id(id), Some(action));
        }
        assert_eq!(tile_action_from_hotkey_id(TILING_HOTKEY_BASE - 1), None);
        assert_eq!(
            tile_action_from_hotkey_id(TILING_HOTKEY_BASE + TileAction::ALL.len() as i32),
            None
        );
    }

    #[test]
    fn dwm_frame_compensation_expands_by_invisible_borders() {
        // Typical Win11 window: 7px invisible border on left/right/bottom, 0px on top.
        let outer = ScreenRect::new(93, 100, 814, 607);
        let visible = ScreenRect::new(100, 100, 800, 600);
        let target = ScreenRect::new(8, 36, 948, 1036);
        let compensated = compensate_dwm_frame_rect(target, outer, visible);
        assert_eq!(compensated, ScreenRect::new(1, 36, 962, 1043));
    }
}
