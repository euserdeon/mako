//! The pointer as it is seen while the app follows it from elsewhere.
//!
//! An app that drags something of its bar, as a tab, follows the real pointer, and has it where its
//! bar is, not where the strip shows it. So the real one is taken as far as the bar is shifted and
//! hidden over the app; this one is drawn where the hand has it, over what is dragged. It lives on a
//! thread of its own, which no app's input is tied to, and only for as long as the drag.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CURSORINFO, CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyWindow, DispatchMessageW,
    DrawIconEx, GetCursorInfo, GetIconInfo, HCURSOR, HICON, ICONINFO, IDC_ARROW, LoadCursorW, MSG,
    PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

/// Draws the pointer `by` to the right of the real one until dropped.
pub(super) struct Ghost {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Ghost {
    pub fn show(by: i32) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stops = stop.clone();
        let thread = std::thread::Builder::new()
            .name("mako-pointer-ghost".into())
            .stack_size(256 * 1024)
            .spawn(move || live(by, &stops))
            .ok()?;
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Drop for Ghost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where the picture of a pointer goes for its tip to be `by` to the right of `at`.
fn spot(at: POINT, by: i32, hot: POINT) -> POINT {
    POINT { x: at.x + by - hot.x, y: at.y - hot.y }
}

/// The picture of a pointer, alpha premultiplied, from it drawn over black and over white: what
/// lets more of the white through is that much clearer. So is any pointer, with alpha or not.
fn picture(over_black: &[u32], over_white: &[u32]) -> Vec<u32> {
    over_black
        .iter()
        .zip(over_white)
        .map(|(&black, &white)| {
            let channel = |pixel: u32, shift: u32| (pixel >> shift) & 0xff;
            let through = (0..3).map(|i| channel(white, i * 8).saturating_sub(channel(black, i * 8)));
            let alpha = 255 - through.max().unwrap_or(0).min(255);
            let colour = |shift| channel(black, shift).min(alpha);
            alpha << 24 | colour(16) << 16 | colour(8) << 8 | colour(0)
        })
        .collect()
}

/// A pointer drawn, with where its tip is in it.
pub(super) struct Drawn {
    cursor: HCURSOR,
    size: SIZE,
    pub hot: POINT,
    pixels: Vec<u32>,
}

fn live(by: i32, stop: &AtomicBool) {
    // SAFETY: A window of this thread, made, moved and destroyed here.
    unsafe {
        let Some(window) = make() else {
            return;
        };
        let mut drawn: Option<Drawn> = None;
        let mut last = None;
        let mut shown = false;
        while !stop.load(Ordering::Acquire) {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            if GetCursorInfo(&mut info).is_ok() {
                // Hidden over the app, the pointer may be told as none: it is what it was.
                let cursor = if info.hCursor.is_invalid() {
                    drawn.as_ref().map_or_else(arrow, |drawn| drawn.cursor)
                } else {
                    info.hCursor
                };
                if drawn.as_ref().is_none_or(|drawn| drawn.cursor != cursor) {
                    drawn = draw(cursor).or(drawn);
                    last = None;
                }
                if let Some(drawn) = &drawn {
                    let at = spot(info.ptScreenPos, by, drawn.hot);
                    if last != Some(at) {
                        put(window, drawn, at);
                        last = Some(at);
                    }
                    if !shown {
                        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                        shown = true;
                    }
                }
            }
            // One look a frame, as the screen shows them.
            let _ = DwmFlush();
        }
        let _ = DestroyWindow(window);
    }
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: What any window does.
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn arrow() -> HCURSOR {
    // SAFETY: A cursor of the system's, shared.
    unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default()
}

/// # Safety
/// On the thread that keeps the window.
pub(super) unsafe fn make() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = w!("MakoPointerGhost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // Made once; again, it is there already.
        RegisterClassW(&wc);
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW;
        CreateWindowExW(ex, class, None, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance.into()), None)
            .ok()
    }
}

/// # Safety
/// `cursor` is one.
pub(super) unsafe fn draw(cursor: HCURSOR) -> Option<Drawn> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(HICON(cursor.0), &mut info).ok()?;
        let hot = POINT { x: info.xHotspot as i32, y: info.yHotspot as i32 };
        let mut size = size_of_bitmap(info.hbmMask);
        if info.hbmColor.is_invalid() {
            // Without colour, the mask is twice as tall: what is cut out, then what is turned.
            size.cy /= 2;
        } else {
            size = size_of_bitmap(info.hbmColor);
        }
        let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        }
        if size.cx <= 0 || size.cy <= 0 {
            return None;
        }
        let black = over(cursor, size, 0)?;
        let white = over(cursor, size, 0x00ff_ffff)?;
        Some(Drawn { cursor, size, hot, pixels: picture(&black, &white) })
    }
}

/// # Safety
/// `bitmap` is one.
unsafe fn size_of_bitmap(bitmap: HBITMAP) -> SIZE {
    let mut bm = BITMAP::default();
    // SAFETY: Into a BITMAP the size of one.
    let read = unsafe {
        GetObjectW(HGDIOBJ(bitmap.0), size_of::<BITMAP>() as i32, Some((&raw mut bm).cast()))
    };
    if read == 0 {
        return SIZE::default();
    }
    SIZE { cx: bm.bmWidth, cy: bm.bmHeight }
}

/// The pointer drawn over one colour, as pixels.
///
/// # Safety
/// `cursor` is one.
unsafe fn over(cursor: HCURSOR, size: SIZE, colour: u32) -> Option<Vec<u32>> {
    unsafe {
        let (dc, bitmap, bits) = canvas(size)?;
        let count = (size.cx * size.cy) as usize;
        let pixels = std::slice::from_raw_parts_mut(bits, count);
        pixels.fill(colour);
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        let drew = DrawIconEx(dc, 0, 0, HICON(cursor.0), size.cx, size.cy, 0, None, DI_NORMAL);
        let out = drew.is_ok().then(|| pixels.to_vec());
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
        out
    }
}

/// # Safety
/// Freed by the caller: the DC with `DeleteDC`, the bitmap with `DeleteObject`.
unsafe fn canvas(size: SIZE) -> Option<(HDC, HBITMAP, *mut u32)> {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        ReleaseDC(None, screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return None;
        };
        Some((dc, bitmap, bits.cast()))
    }
}

/// # Safety
/// `window` is a layered one of this thread.
pub(super) unsafe fn put(window: HWND, drawn: &Drawn, at: POINT) {
    unsafe {
        let Some((dc, bitmap, bits)) = canvas(drawn.size) else {
            return;
        };
        std::slice::from_raw_parts_mut(bits, drawn.pixels.len()).copy_from_slice(&drawn.pixels);
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let from = POINT::default();
        let _ = UpdateLayeredWindow(
            window,
            None,
            Some(&at),
            Some(&drawn.size),
            Some(dc),
            Some(&from),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the arrow, the hand and the text pointer at fixed places on the display left of the
    /// main one, for as long as `MAKO_GHOST_SECONDS` says, to be looked at next to the real ones.
    #[test]
    #[ignore = "shows windows; run by hand on the second display"]
    fn ghost_live() {
        use windows::Win32::UI::WindowsAndMessaging::{IDC_HAND, IDC_IBEAM};
        let seconds = std::env::var("MAKO_GHOST_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5u64);
        // SAFETY: Windows of this thread, shown and destroyed here.
        unsafe {
            let shown: Vec<HWND> = [IDC_ARROW, IDC_HAND, IDC_IBEAM]
                .into_iter()
                .enumerate()
                .filter_map(|(i, name)| {
                    let window = make()?;
                    let drawn = draw(LoadCursorW(None, name).ok()?)?;
                    let at = spot(POINT { x: -700 + 60 * i as i32, y: 300 }, 0, drawn.hot);
                    put(window, &drawn, at);
                    let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                    Some(window)
                })
                .collect();
            assert_eq!(shown.len(), 3);
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            for window in shown {
                let _ = DestroyWindow(window);
            }
        }
    }

    #[test]
    fn the_tip_of_the_pointer_seen_is_as_far_right_of_the_real_one_as_the_bar_is_shifted() {
        let at = POINT { x: -500, y: 40 };
        let hot = POINT { x: 3, y: 2 };
        assert_eq!(spot(at, 70, hot), POINT { x: -433, y: 38 });
        assert_eq!(spot(at, 105, hot), POINT { x: -398, y: 38 });
    }

    #[test]
    fn what_lets_the_white_through_is_clear_and_the_rest_keeps_its_colour() {
        let (clear, solid_black, solid_white) = (0, 1, 2);
        let black = [0x00_00_00_00, 0x00_00_00_00, 0x00_ff_ff_ff, 0x00_40_40_40];
        let white = [0x00_ff_ff_ff, 0x00_00_00_00, 0x00_ff_ff_ff, 0x00_bf_bf_bf];
        let seen = picture(&black, &white);
        assert_eq!(seen[clear] >> 24, 0);
        assert_eq!(seen[solid_black], 0xff_00_00_00);
        assert_eq!(seen[solid_white], 0xff_ff_ff_ff);
        // Half through: half clear, its colour premultiplied.
        assert_eq!(seen[3], 0x80_40_40_40);
    }
}
