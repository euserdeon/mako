//! Takes the picture of another app's title bar and asks it what is where.
//!
//! It waits for the app, so it runs on a thread of its own: an app that hangs holds up that
//! thread and nothing else.

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    HTCAPTION, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, IsHungAppWindow, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, SendMessageTimeoutW, WM_NCHITTEST,
};

use super::read::{Picture, Reading, Told, read};
use crate::gdi_dib::DibSurface;
use crate::window_query::{frame_rect, window_rect};

/// How long one answer is waited for.
const ANSWER_MS: u32 = 120;
/// Draws what the window composes on the GPU too (`PW_RENDERFULLCONTENT`).
const FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// What one look at a window gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Probe {
    pub frame: ScreenRect,
    pub reading: Reading,
    /// Windows draws this bar, not the app.
    pub standard: bool,
    /// Free stretches of the bar that drag the window, from its left end.
    pub grips: Vec<(i32, i32)>,
}

/// What `hwnd` says is at a place of the screen. `None` when it does not answer in time, or is
/// out of reach (an app that runs as administrator).
pub(super) fn hit(hwnd: HWND, x: i32, y: i32) -> Option<u32> {
    let place = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
    let mut answer = 0usize;
    // SAFETY: A bounded question with no pointers but the answer's.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(place as i32 as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            ANSWER_MS,
            Some(&mut answer),
        )
    };
    (sent.0 != 0).then_some(answer as u32)
}

/// Whether a hit there drags the window.
pub(super) fn drags(hit: u32) -> bool {
    hit == HTCAPTION || hit == HTTOP
}

fn is_button(hit: u32) -> bool {
    matches!(hit, HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
}

/// The strip of `hwnd` that is at most `height` tall, from its visible top left corner.
fn picture(hwnd: HWND, window: ScreenRect, frame: ScreenRect, height: i32) -> Option<Picture> {
    let (dx, dy) = (frame.x - window.x, frame.y - window.y);
    let height = height.min(window.height - dy);
    if dx < 0 || dy < 0 || height <= 0 || dx + frame.width > window.width {
        return None;
    }
    // Only its top is kept: the rest is drawn outside of the bitmap.
    let mut dib = DibSurface::new(window.width as u32, (dy + height) as u32).ok()?;
    // SAFETY: The window draws itself into our bitmap.
    if !unsafe { PrintWindow(hwnd, dib.mem_dc(), FULL_CONTENT) }.as_bool() {
        return None;
    }
    let stride = window.width as usize;
    let all = dib.pixels_mut();
    let mut pixels = Vec::with_capacity((frame.width * height) as usize);
    for y in dy..dy + height {
        let start = y as usize * stride + dx as usize;
        pixels.extend_from_slice(&all[start..start + frame.width as usize]);
    }
    Some(Picture {
        pixels,
        width: frame.width,
        height,
    })
}

/// What the window and Windows say of its buttons.
fn told(hwnd: HWND, window: ScreenRect, frame: ScreenRect, scale: f32) -> Option<Told> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let mut bounds = RECT::default();
    // SAFETY: Reads one rectangle of the window's frame.
    let _ = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&raw mut bounds).cast(),
            size_of::<RECT>() as u32,
        )
    };
    let by_windows = (bounds.right - bounds.left > px(40.0) && bounds.bottom > bounds.top)
        .then(|| (window.x + bounds.left - frame.x, bounds.bottom - bounds.top));

    let mut client = POINT::default();
    // SAFETY: Plain read.
    let _ = unsafe { ClientToScreen(hwnd, &mut client) };
    if client.y - frame.y >= px(20.0) {
        return Some(Told {
            buttons: Some(by_windows?),
            exact: false,
            standard: true,
        });
    }

    // One that does not answer is not asked again for every point.
    hit(hwnd, frame.x + frame.width / 2, frame.y + px(10.0))?;
    let at = |x: i32, y: i32| hit(hwnd, frame.x + x, frame.y + y).is_some_and(is_button);
    let from = (frame.width - px(230.0)).max(0);
    for row in [10.0, 18.0, 6.0, 26.0].map(px) {
        let Some(mut left) = (from..frame.width)
            .step_by(px(6.0).max(1) as usize)
            .find(|&x| at(x, row))
        else {
            continue;
        };
        while left > 0 && at(left - 1, row) {
            left -= 1;
        }
        let close = frame.width - px(20.0);
        let mut bottom = row;
        while bottom < px(120.0) && at(close, bottom) {
            bottom += 1;
        }
        if bottom > px(20.0) {
            return Some(Told {
                buttons: Some((left, bottom)),
                exact: true,
                standard: false,
            });
        }
    }
    Some(Told {
        buttons: by_windows,
        exact: false,
        standard: false,
    })
}

/// Looks at the bar of `hwnd`. `shown` is how much of it is moved now, kept if it still fits.
/// `None` when there is nothing to put on the left, or no way to see it.
pub(super) fn probe(hwnd: HWND, shift: i32, scale: f32, shown: Option<i32>) -> Option<Probe> {
    // SAFETY: Plain read.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return None;
    }
    let (window, frame) = (window_rect(hwnd)?, frame_rect(hwnd)?);
    let told = told(hwnd, window, frame, scale)?;
    let picture = picture(hwnd, window, frame, (140.0 * scale).round() as i32)?;
    let row = frame.y
        + told
            .buttons
            .map_or((16.0 * scale) as i32, |(_, bottom)| bottom / 2);
    let dragged = |x: i32| {
        if told.standard {
            return Some(true);
        }
        hit(hwnd, frame.x + x, row).map(drags)
    };
    let reading = read(&picture, told, shift, scale, shown, dragged)?;
    let free_from = reading.cut() + shift;
    let grips = reading
        .plain()
        .iter()
        .map(|&(from, to)| (from.max(free_from), to))
        .filter(|&(from, to)| {
            to - from > 8
                && [from + 2, (from + to) / 2, to - 3]
                    .iter()
                    .all(|&x| dragged(x) == Some(true))
        })
        .collect();
    Some(Probe {
        frame,
        reading,
        standard: told.standard,
        grips,
    })
}
