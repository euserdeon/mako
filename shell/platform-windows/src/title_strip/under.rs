//! What covers an app's own buttons while its window is dragged. The strip is of windows of its own,
//! which go after the app's and are at times a frame late. This one is inside of the app's window:
//! Windows moves the two as one, and cuts it at the edge and at the round corner.
//!
//! Being inside ties the input of its thread to that of the app's, so that either may hold up the
//! other. Each has a thread to itself, which does nothing else and ties no two apps together, the
//! pointer never sees it, and it is gone as soon as the window rests.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, ClientToScreen, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GW_HWNDPREV, GetClientRect,
    GetWindow, HWND_TOP, IsWindow, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, RegisterClassW, SWP_NOACTIVATE,
    SWP_NOCOPYBITS, SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetWindowPos, ULW_ALPHA, UpdateLayeredWindow, WM_NULL, WM_QUIT, WNDCLASSW,
    WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
    WS_EX_TRANSPARENT,
};
use windows::core::w;

use super::Pace;
use crate::gdi_dib::DibSurface;

/// All of the bar with nothing on it, `width` by `height`, from its top left corner at `corner` of
/// the screen and on past its right end, as the window may get wider before the next look. What is
/// before `from` is not shown, and that is as far from the right end of the window at any width.
pub(super) struct Shape {
    pub pixels: Vec<u32>,
    pub width: i32,
    pub height: i32,
    pub corner: POINT,
    pub from: i32,
}

pub(super) struct Under {
    up: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    /// The app put a window of its own over it.
    overrun: Arc<AtomicBool>,
    thread: Arc<AtomicU32>,
}

impl Under {
    /// Puts it up over what is in `target`. It is there once [`Self::is_up`] says so, and never in
    /// an app that does not take it.
    pub fn put(target: HWND, shape: Shape) -> Option<Self> {
        let this = Self {
            up: Arc::default(),
            over: Arc::default(),
            overrun: Arc::default(),
            thread: Arc::default(),
        };
        let (up, over) = (Arc::clone(&this.up), Arc::clone(&this.over));
        let overrun = Arc::clone(&this.overrun);
        let (id, raw) = (Arc::clone(&this.thread), target.0 as isize);
        std::thread::Builder::new()
            .name("mako-title-under".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                // SAFETY: Plain read.
                id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
                cover(super::window(raw), &shape, &up, &over, &overrun);
                up.store(false, Ordering::Release);
            })
            .ok()?;
        Some(this)
    }

    pub fn is_up(&self) -> bool {
        self.up.load(Ordering::Acquire)
    }

    /// Whether the app put a window of its own over it: it is put back on top at once, but what the
    /// app draws there may be seen for a frame meanwhile, every time.
    pub fn is_overrun(&self) -> bool {
        self.overrun.load(Ordering::Acquire)
    }
}

impl Drop for Under {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
        let thread = self.thread.load(Ordering::Acquire);
        if thread != 0 {
            // SAFETY: Only wakes it, to see that it is over; nobody waits for it.
            let _ = unsafe { PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// All of the life of one, on its thread.
fn cover(target: HWND, shape: &Shape, up: &AtomicBool, over: &AtomicBool, overrun: &AtomicBool) {
    let Some(width) = inside(target) else {
        return;
    };
    let mut corner = shape.corner;
    // SAFETY: A plain conversion.
    if !unsafe { ScreenToClient(target, &mut corner) }.as_bool() || corner.y < 0 {
        // A bar that Windows draws is not inside: nothing can be put over it there.
        return;
    }
    let from_right = width - corner.x - shape.from;
    let Some((window, bar)) = create(target, shape, corner) else {
        return;
    };
    // Of one colour along, it looks the same wherever it is.
    let even = shape.pixels.chunks_exact(shape.width as usize).all(|row| {
        row[shape.from as usize..]
            .iter()
            .all(|ink| *ink == row[row.len() - 1])
    });
    // SAFETY: This very thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    up.store(true, Ordering::Release);

    let pace = Pace::new();
    let mut at = corner.x + shape.from;
    let mut msg = MSG::default();
    // SAFETY: Our own window on our own thread, and reads of the app's, which may go at any time
    // and takes ours with it.
    unsafe {
        while !over.load(Ordering::Acquire) && IsWindow(Some(window)).as_bool() {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break;
                }
                DispatchMessageW(&msg);
            }
            let Some(width) = inside(target) else {
                break;
            };
            if width - from_right != at {
                at = width - from_right;
                let flags = SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_NOREDRAW
                    | SWP_NOCOPYBITS
                    | SWP_NOSENDCHANGING;
                let _ = SetWindowPos(window, None, at, corner.y, 0, 0, flags);
                if !even {
                    // The colours stay where the app has them: at the left end.
                    let _ = show(window, &bar, shape, at - corner.x);
                }
            }
            // An app may have its buttons in a window of their own, which it puts over all others in
            // it as its size changes.
            if GetWindow(window, GW_HWNDPREV).is_ok_and(|over| !over.is_invalid()) {
                overrun.store(true, Ordering::Release);
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING;
                let _ = SetWindowPos(window, Some(HWND_TOP), 0, 0, 0, 0, flags);
            }
            let turn = pace.as_ref().and_then(Pace::next);
            let wait = if turn.is_some() { u32::MAX } else { 1 };
            let turn = turn.as_ref().map(std::slice::from_ref);
            MsgWaitForMultipleObjectsEx(turn, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        let _ = DestroyWindow(window);
    }
}

/// How wide the inside of a window is, where that ends with the window.
fn inside(target: HWND) -> Option<i32> {
    let mut rect = RECT::default();
    // SAFETY: Plain read.
    unsafe { GetClientRect(target, &mut rect) }.ok()?;
    (rect.right > 0).then_some(rect.right)
}

/// Shows the bar from its column `from` on.
fn show(window: HWND, bar: &DibSurface, shape: &Shape, from: i32) -> windows::core::Result<()> {
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let from = from.clamp(0, shape.width - 1);
    let size = SIZE {
        cx: shape.width - from,
        cy: shape.height,
    };
    // SAFETY: Our own window and bitmap, alive through the call.
    unsafe {
        UpdateLayeredWindow(
            window,
            None,
            None,
            Some(&size),
            Some(bar.mem_dc()),
            Some(&POINT { x: from, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
}

fn create(target: HWND, shape: &Shape, corner: POINT) -> Option<(HWND, DibSurface)> {
    let class = w!("MakoTitleUnder");
    let (width, height) = (shape.width, shape.height);
    let mut dib = DibSurface::new(u32::try_from(width).ok()?, u32::try_from(height).ok()?).ok()?;
    let count = (width * height) as usize;
    dib.pixels_mut()
        .get_mut(..count)?
        .copy_from_slice(shape.pixels.get(..count)?);
    // SAFETY: Our own module, class, window and bitmap, all alive through the calls.
    unsafe {
        let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        // The first one registers it; for the others it is there.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module,
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
            class,
            None,
            WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED,
            corner.x + shape.from,
            corner.y,
            width - shape.from,
            height,
            Some(target),
            None,
            Some(module),
            None,
        )
        .ok()?;
        let shown = show(window, &dib, shape, shape.from).and_then(|()| {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(window, Some(HWND_TOP), 0, 0, 0, 0, flags)
        });
        // One the app has elsewhere than it was put, as one with other units does, is of no use.
        let mut place = POINT::default();
        let right = ClientToScreen(window, &mut place).as_bool()
            && (place.x, place.y) == (shape.corner.x + shape.from, shape.corner.y);
        if shown.is_err() || !right {
            let _ = DestroyWindow(window);
            return None;
        }
        Some((window, dib))
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: Nothing of it is ours to answer.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GW_HWNDNEXT, SET_WINDOW_POS_FLAGS, SWP_NOZORDER,
    };

    use super::*;

    /// Puts a red one over the buttons of the window `MAKO_UNDER_TARGET` names, which is to be on
    /// the display left of the main one, nudges that window as a drag does, and tells how long the
    /// cover was under what the app keeps over its buttons each time.
    #[test]
    #[ignore = "puts a window inside of an app's; run by hand on the second display"]
    fn under_live() {
        let Some(raw) = std::env::var("MAKO_UNDER_TARGET")
            .ok()
            .and_then(|hex| isize::from_str_radix(hex.trim_start_matches("0x"), 16).ok())
        else {
            return;
        };
        let target = super::super::window(raw);
        let mut origin = POINT::default();
        let mut client = RECT::default();
        // SAFETY: Plain reads.
        unsafe {
            assert!(ClientToScreen(target, &mut origin).as_bool());
            GetClientRect(target, &mut client).unwrap();
        }
        let (width, height) = (client.right + 40, 32);
        let shape = Shape {
            pixels: vec![0xffff_0000; (width * height) as usize],
            width,
            height,
            corner: origin,
            from: client.right - 160,
        };
        let under = Under::put(target, shape).expect("a thread");
        let until = Instant::now() + Duration::from_secs(2);
        while !under.is_up() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(under.is_up(), "the cover was not put up");
        // SAFETY: Reads, and moves of the app's window by a pixel, as a drag does.
        let ours = unsafe { FindWindowExW(Some(target), None, w!("MakoTitleUnder"), None) }.unwrap();
        // Nothing before it among the windows in the app's.
        let on_top = || unsafe { GetWindow(ours, GW_HWNDPREV) }.is_err();
        let mut rect = RECT::default();
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(target, &mut rect) };
        let (mut under_for, mut times) = (Vec::new(), 0);
        // As its top edge is dragged, by a pixel: or, with `MAKO_UNDER_MOVE`, as it is moved.
        let moves = std::env::var_os("MAKO_UNDER_MOVE").is_some();
        let raises = std::env::var_os("MAKO_UNDER_RAISE").is_some();
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        for i in 0..30 {
            let flags: SET_WINDOW_POS_FLAGS = SWP_NOZORDER | SWP_NOACTIVATE;
            let (x, y, high) = if moves {
                (rect.left + (i % 2), rect.top, h)
            } else {
                (rect.left, rect.top + (i % 2), h - (i % 2))
            };
            let _ = unsafe { SetWindowPos(target, None, x, y, w, high, flags) };
            if raises {
                // As an app that puts its own windows over all others in it does.
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                if let Ok(next) = unsafe { GetWindow(ours, GW_HWNDNEXT) } {
                    let _ = unsafe { SetWindowPos(next, Some(HWND_TOP), 0, 0, 0, 0, flags) };
                }
            }
            // Watched until the next move: the app may put its own over a moment later.
            let moved = Instant::now();
            let (mut since, mut under_now) = (None, 0u128);
            while moved.elapsed() < Duration::from_millis(33) {
                match (on_top(), since) {
                    (false, None) => since = Some(Instant::now()),
                    (true, Some(then)) => {
                        under_now += then.elapsed().as_micros();
                        since = None;
                    }
                    _ => {}
                }
                std::thread::yield_now();
            }
            if let Some(then) = since {
                under_now += then.elapsed().as_micros();
            }
            if under_now > 0 {
                times += 1;
                under_for.push(under_now);
            }
        }
        let flags: SET_WINDOW_POS_FLAGS = SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = unsafe { SetWindowPos(target, None, rect.left, rect.top, w, h, flags) };
        drop(under);
        let worst = under_for.iter().max().copied().unwrap_or(0);
        let mean = under_for.iter().sum::<u128>() / under_for.len().max(1) as u128;
        println!("under the app's own after {times} of 30 moves: mean {mean} us, worst {worst} us");
    }
}
