//! Takes the picture of another app's title bar and asks it what is where.
//!
//! It waits for the app, so it runs on a thread of its own: an app that hangs holds up that
//! thread and nothing else.

use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, GetLastError, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_INMENUMODE, GUI_POPUPMENUMODE, GUITHREADINFO, GWL_STYLE, GetGUIThreadInfo, GetWindowLongW,
    GetWindowThreadProcessId, HTCAPTION, HTCLOSE, HTMAXBUTTON, HTMENU, HTMINBUTTON, HTTOP, IsHungAppWindow, IsZoomed, OBJID_CARET,
    SMTO_ABORTIFHUNG, GetForegroundWindow,
    SMTO_BLOCK, SendMessageTimeoutW, WM_NCHITTEST, WM_NULL, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};
use windows::core::Interface;

use super::bare;
use super::paint::Pressed;
use super::read::{
    Picture, Reading, Room, Told, Unread, across, glyphs_middle, goes_on, has_own_lights, left_ink, read_bar,
};
use crate::gdi_dib::DibSurface;
use super::strip::Reach;
use crate::window_query::{alive, class_name, frame_rect, is_cloaked, window_rect};

/// How long one answer is waited for.
const ANSWER_MS: u32 = 120;
/// How long an app may be busy, as it starts or works on something, and still be waited for.
const BUSY_FOR: Duration = Duration::from_secs(120);
/// Draws what the window composes on the GPU too (`PW_RENDERFULLCONTENT`).
const FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// What one look at a window gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Probe {
    pub frame: ScreenRect,
    pub reading: Reading,
    /// Windows draws this bar, not the app.
    pub standard: bool,
    /// Windows or the app said where its buttons are: they were not only seen.
    pub told: bool,
    /// Free stretches of the bar that drag the window, from its left end.
    pub grips: Vec<(i32, i32)>,
    /// The app has a menu of its own in the bar, which only follows the real pointer.
    pub menu: bool,
    /// Where its buttons go on to the edge of the window.
    pub pressed: Pressed,
    /// Its own buttons are gone: there is nothing to cover.
    pub bare: bool,
    /// They were to go, and did not.
    pub stays_dressed: bool,
    pub answers: Answers,
}

/// What is shown now, to be kept where the new look says nearly the same.
#[derive(Debug, Clone)]
pub(super) struct Shown {
    pub reading: Reading,
    /// It is how the last window like this one was: this one has not been seen yet.
    pub guessed: bool,
    /// The app itself told of it.
    pub exact: bool,
    /// What the app answered of its buttons until now.
    pub answers: Answers,
}

/// How far down the buttons of an app answered when it was last asked, behind other windows and in
/// front, and the furthest they ever did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Answers {
    last: [Option<i32>; 2],
    furthest: i32,
}

impl Answers {
    fn take(&mut self, front: bool, bottom: i32) {
        self.last[usize::from(front)] = Some(bottom);
        self.furthest = self.furthest.max(bottom);
    }

    /// Whether the app still says that its bar is `height` tall, or never did: then it was seen so.
    fn stand_by(&self, height: i32) -> bool {
        self.furthest < height || self.last.iter().flatten().any(|bottom| *bottom >= height)
    }
}

impl Shown {
    /// Whether what is over the bar `from` there on came since it was seen last. Of a bar that was
    /// not seen yet nobody knows: what is there belongs to it.
    fn is_news(&self, from: i32) -> bool {
        !self.guessed && self.reading.across.is_none_or(|known| (known - from).abs() > 2)
    }
}

/// Where something of the app's came over the bar that is `shown`, if anything did. What seems to lie
/// over one that is not where the window has its bar is the app's own page: that one was read as the
/// app showed something else, and has to go. Nor is what the app shows in place of all of its bar over it:
/// there is no bar then.
fn came_over(picture: &Picture, told: Told, shown: &Shown, shift: i32, scale: f32) -> Option<i32> {
    let bar = &shown.reading;
    if told.standard || bar.is_gone(picture, told, shift, scale) || !bar.is_bar_of(picture, told, scale) {
        return None;
    }
    across(picture, shown.reading.height, scale).filter(|from| shown.is_news(*from))
}

/// What one look at a window came to.
#[derive(Debug)]
pub(super) enum Look {
    /// Nothing to see yet, or no buttons to put on the left.
    Nothing,
    /// The app has its buttons on the left already: it is left alone.
    Own,
    /// The start of its bar goes on below it: no room for the marbles. Only this window keeps
    /// its own buttons, others of the app need not.
    NoRoom,
    Bar(Box<Probe>),
    /// Something of the app's came over the bar, from here to the right: a palette, a search.
    /// With the colours the bar has at its left end by then.
    Covered(i32, Option<Vec<u32>>),
}

/// Started once on a thread that asks apps through COM, and ended with it.
pub(super) struct Com(bool);

impl Com {
    pub fn start() -> Self {
        // SAFETY: Ended on the same thread, when dropped.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Pairs with the start.
            unsafe { CoUninitialize() };
        }
    }
}

/// How far down the screen the text cursor in `hwnd` is. Waits for the app.
pub(super) fn caret_top(hwnd: HWND, _com: &Com) -> Option<i32> {
    // SAFETY: Plain reads, through an object released before COM ends on this thread.
    unsafe {
        if IsHungAppWindow(hwnd).as_bool() {
            return None;
        }
        let mut found = std::ptr::null_mut();
        let id = OBJID_CARET.0 as u32;
        AccessibleObjectFromWindow(hwnd, id, &IAccessible::IID, &mut found).ok()?;
        let caret = (!found.is_null()).then(|| IAccessible::from_raw(found))?;
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        let whole = VARIANT::from(0i32);
        caret
            .accLocation(&mut x, &mut y, &mut w, &mut h, &whole)
            .ok()?;
        (h > 0).then_some(y + h / 2)
    }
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

pub(super) fn is_button(hit: u32) -> bool {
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

/// Where a bar that Windows draws ends: at the app's own content, which is never the strip's to
/// cover, or at the end of its buttons when a menu is in between.
fn end_of_standard(buttons: i32, content: i32, near: i32) -> i32 {
    if content - buttons <= near { content } else { buttons }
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
        .then(|| {
            // From the edge of the window, which is off the screen when it is maximized.
            let (left, bottom) = (window.x + bounds.left, window.y + bounds.bottom);
            (left - frame.x, bottom - frame.y)
        });

    // SAFETY: Plain read.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let many = style & (WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) != 0;
    let mut client = POINT::default();
    // SAFETY: Plain read.
    let _ = unsafe { ClientToScreen(hwnd, &mut client) };
    if client.y - frame.y >= px(20.0) {
        let (left, bottom) = by_windows?;
        return Some(Told {
            buttons: Some((left, end_of_standard(bottom, client.y - frame.y, px(4.0)))),
            exact: false,
            standard: true,
            many,
        });
    }

    // Where they are gone, they are kept free for all that: the app has nothing there.
    if let Some((own, bottom)) = bare::was(hwnd, scale) {
        return Some(Told {
            buttons: Some(((frame.width - own).max(0), bottom)),
            exact: true,
            standard: false,
            many,
        });
    }

    // One that does not answer is not asked again for every point.
    hit(hwnd, frame.x + frame.width / 2, frame.y + px(10.0))?;
    // One that did not answer once, busy as it opens or closes, told nothing of where its buttons
    // end: what is known of it is better than half of that.
    let silent = std::cell::Cell::new(false);
    let at = |x: i32, y: i32| {
        let answer = hit(hwnd, frame.x + x, frame.y + y);
        silent.set(silent.get() || answer.is_none());
        answer.is_some_and(is_button)
    };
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
        if silent.get() {
            return None;
        }
        if bottom > px(20.0) {
            return Some(Told {
                buttons: Some((left, bottom)),
                exact: true,
                standard: false,
                many,
            });
        }
    }
    if silent.get() {
        return None;
    }
    Some(Told {
        buttons: by_windows,
        exact: false,
        standard: false,
        many,
    })
}

/// Whether the app has a menu open.
pub(super) fn in_menu(hwnd: HWND) -> bool {
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Plain reads into a structure of the size it says.
    let read = unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(hwnd, None), &raw mut about) };
    read.is_ok() && (about.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE)).0 != 0
}

/// Whether a menu at `menu` is one of the bar's: right below it, and not just opened somewhere.
pub(super) fn hangs_from_bar(menu: ScreenRect, frame: ScreenRect, height: i32, scale: f32) -> bool {
    let below = menu.y - (frame.y + height);
    below.abs() <= (8.0 * scale).round() as i32 && menu.x < frame.right() && menu.right() > frame.x
}

/// Whether an app takes messages right now.
pub(super) fn answers(hwnd: HWND) -> bool {
    let mut answer = 0usize;
    let (nothing, flags) = ((WPARAM(0), LPARAM(0)), SMTO_ABORTIFHUNG | SMTO_BLOCK);
    // SAFETY: A bounded question with no pointers but the answer's.
    let sent = unsafe {
        SendMessageTimeoutW(hwnd, WM_NULL, nothing.0, nothing.1, flags, 60, Some(&mut answer))
    };
    sent.0 != 0
}

/// Waits for an app that is busy, as one that is starting is, until it answers again. `None` when it
/// does not for long, or is gone; otherwise whether there was anything to wait for.
pub(super) fn wait_for(hwnd: HWND) -> Option<bool> {
    let until = Instant::now() + BUSY_FOR;
    for turn in 0.. {
        let mut answer = 0usize;
        let timeout = if turn == 0 { ANSWER_MS } else { 1000 };
        // SAFETY: A bounded question with no pointers but the answer's. It is waited for also when
        // Windows takes the app for hung, in a thread with nothing else to do.
        let sent = unsafe {
            let (message, flags) = (WM_NULL, SMTO_BLOCK);
            SendMessageTimeoutW(hwnd, message, WPARAM(0), LPARAM(0), flags, timeout, Some(&mut answer))
        };
        if sent.0 != 0 {
            return Some(turn > 0);
        }
        // SAFETY: Reads why.
        let refused = unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        // One that Windows hid and put to sleep answers once it is back, which is told of.
        let asleep = turn > 0 && is_cloaked(hwnd);
        if refused || asleep || !alive(hwnd) || Instant::now() > until {
            return None;
        }
    }
    None
}

/// Whether the app has a menu of its own drawn in its bar, as far as `to`. It opens under the real
/// pointer and follows it from one name to the next, where the app has them: for as long as it is
/// open, the bar has to be there too.
fn has_menu(hwnd: HWND, frame: ScreenRect, row: i32, to: i32, scale: f32) -> bool {
    let step = (14.0 * scale).round().max(1.0) as usize;
    (0..to)
        .step_by(step)
        .map_while(|x| hit(hwnd, frame.x + x, row))
        .any(|what| what == HTMENU)
}

/// Looks at the bar of `hwnd`. What is `shown` of it now is kept if it still fits.
pub(super) fn look(
    hwnd: HWND,
    shift: i32,
    scale: f32,
    shown: Option<Shown>,
    undress: bool,
) -> Look {
    look_at(hwnd, shift, scale, shown, undress).unwrap_or(Look::Nothing)
}

fn look_at(
    hwnd: HWND,
    shift: i32,
    scale: f32,
    shown: Option<Shown>,
    undress: bool,
) -> Option<Look> {
    // SAFETY: Plain read.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return None;
    }
    let (window, frame) = (window_rect(hwnd)?, frame_rect(hwnd)?);
    let mut told = told(hwnd, window, frame, scale)?;
    let picture = picture(hwnd, window, frame, (140.0 * scale).round() as i32)?;
    let shown = shown.map(|shown| Shown { reading: shown.reading.at_width(picture.width), ..shown });
    let mut answers = shown.as_ref().map_or_else(Answers::default, |shown| shown.answers);
    if let Some((left, bottom)) = told.buttons
        && told.exact
    {
        // SAFETY: Plain read.
        answers.take(unsafe { GetForegroundWindow() } == hwnd, bottom);
        if let Some(shown) = &shown {
            told.buttons = Some((left, as_far_down(&picture, (left, bottom), shown, &answers, scale)));
        }
    }
    if !told.standard && has_own_lights(&picture, scale) {
        return Some(Look::Own);
    }
    if let Some(shown) = &shown
        && let Some(from) = came_over(&picture, told, shown, shift, scale)
    {
        let ink = left_ink(&picture, shown.reading.height, scale);
        return Some(Look::Covered(from, ink));
    }
    let row = frame.y
        + told
            .buttons
            .map_or((16.0 * scale) as i32, |(_, bottom)| bottom / 2);
    let menu = !told.standard && Reach::of(&class_name(hwnd)) == Reach::Automation && {
        let to = told.buttons.map_or(frame.width, |(left, _)| left);
        has_menu(hwnd, frame, row, to.min((520.0 * scale) as i32), scale)
    };
    let dragged = |x: i32| {
        if told.standard {
            return Some(true);
        }
        hit(hwnd, frame.x + x, row).map(drags)
    };
    let shown = shown.map(|shown| shown.reading);
    let mut reading = match read_bar(&picture, told, shift, scale, shown.as_ref(), dragged) {
        Ok(reading) => reading,
        Err(Unread::NoRoom) => return Some(Look::NoRoom),
        Err(Unread::Nothing) => return None,
    };
    // Another title in a tab has its middle a pixel off: the lights do not hop for that.
    if let Some(shown) = &shown
        && shown.height == reading.height
        && (shown.middle - reading.middle).abs() <= 2
    {
        reading.middle = shown.middle;
    }
    // The crosses of narrow tabs go: it is a bar with tabs all the same.
    if shown.is_some_and(|shown| shown.tabs) && !reading.is_blank() {
        reading.tabs = true;
        reading.room = Room::Whole;
    }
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
    let (buttons, middle) = (reading.buttons, reading.middle);
    let pressed = pressed(hwnd, frame, buttons, middle);
    // Those Windows draws need not be covered: they can go.
    let drawn = (undress && told.exact && !bare::is(hwnd)).then(|| bare::drawn_at(hwnd)).flatten();
    let by_windows = drawn.is_some_and(|at| {
        let near = |a: i32, b: i32, off: f32| (a - b).abs() <= (off * scale).round() as i32;
        near(at.left, buttons, 6.0)
            && glyphs_middle(&picture, scale)
                .is_some_and(|glyphs| near((at.top + at.bottom) / 2, glyphs, 2.0))
    });
    let taken = by_windows && bare::undress(hwnd, (frame.width - buttons, reading.height), scale);
    Some(Look::Bar(Box::new(Probe {
        frame,
        reading,
        standard: told.standard,
        told: told.standard || told.exact,
        grips,
        menu,
        pressed,
        bare: bare::is(hwnd),
        stays_dressed: by_windows && !taken,
        answers,
    })))
}

/// How far down a bar goes whose buttons answer to `bottom`. They may answer less far down in front than
/// behind others: the strip stays as tall as the taller of the two, and does not jump, for as long as it
/// is the bar there all the same. An app may also make its bar less tall, as with its zoom.
fn as_far_down(
    picture: &Picture,
    (left, bottom): (i32, i32),
    shown: &Shown,
    answers: &Answers,
    scale: f32,
) -> i32 {
    let tall = shown.reading.height;
    let near = (1..=(16.0 * scale) as i32).contains(&(tall - bottom));
    let stays = shown.exact && near && answers.stand_by(tall) && goes_on(picture, (bottom, tall), left);
    if stays { tall } else { bottom }
}

/// Whether what is at the very edge of the window, by its buttons, is one of them. Maximized it is
/// in every app, and says nothing of how the window is otherwise.
fn pressed(hwnd: HWND, frame: ScreenRect, buttons: i32, middle: i32) -> Pressed {
    // SAFETY: Plain read.
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        return Pressed::default();
    }
    let at = |x: i32, y: i32| hit(hwnd, frame.x + x, frame.y + y).is_some_and(is_button);
    Pressed { top: at((buttons + frame.width) / 2, 0), right: at(frame.width - 1, middle) }
}

/// What the probe found in words, and the bar before and after in one picture.
#[cfg(test)]
pub(super) fn preview(hwnd: HWND, shift: i32, scale: f32) -> (String, i32, i32, Vec<u8>) {
    use super::paint;

    let (window, frame) = (window_rect(hwnd).unwrap(), frame_rect(hwnd).unwrap());
    let told = told(hwnd, window, frame, scale);
    let before = picture(hwnd, window, frame, 60).unwrap();
    let (w, h) = (before.width, before.height);
    let mut after = before.pixels.clone();
    let look = look(hwnd, shift, scale, None, false);
    let other = format!("{look:?}").chars().take(20).collect::<String>();
    let probe = if let Look::Bar(probe) = look { Some(probe) } else { None };
    // Looked at again as the strips do once it is shown, the reading of the first look kept.
    let again = probe.as_ref().map(|probe| {
        let shown = Shown {
            reading: probe.reading.clone(),
            guessed: false,
            exact: probe.told && !probe.standard,
            answers: probe.answers,
        };
        let next = self::look(hwnd, shift, scale, Some(shown), false);
        match next {
            Look::Bar(next) => format!("again Bar, left ink {:08x?}", &next.reading.left_ink[..4]),
            other => format!("again {:?}", format!("{other:?}").chars().take(30).collect::<String>()),
        }
    });
    let words = probe.as_ref().map_or_else(
        || format!("nothing: {other}, told {told:?}"),
        |probe| {
            let r = &probe.reading;
            format!(
                "{}x{} middle {} buttons {} room {:?} across {:?} edge {:?} left ink {:08x?} {} told {told:?}",
                r.width,
                r.height,
                r.middle,
                r.buttons,
                r.room,
                r.across,
                r.edge,
                &r.left_ink[..4],
                again.unwrap_or_default()
            )
        },
    );
    if let Some(probe) = &probe {
        let r = &probe.reading;
        let cut = r.cut();
        let lights = paint::lights(
            (shift, r.height),
            &paint::lights_layout(r.middle, scale),
            &mako_chrome::WindowChromeState::new(mako_chrome::WindowCapabilities {
                closable: true,
                minimizable: true,
                maximizable: true,
                resizable: true,
            }),
            &mako_chrome::ChromeAnimation::default().snapshot(),
            paint::is_dark(&r.left_ink),
            &mut mako_chrome::TrafficLightRasterCache::new(),
        );
        for y in 0..r.height.min(h) {
            let row = (y * w) as usize;
            for x in r.buttons.max(cut + shift)..w {
                after[row + x as usize] = r.right_ink[y as usize];
            }
            for x in 0..(cut + shift).min(w) {
                after[row + x as usize] = r.left_ink[y as usize];
            }
            for x in 2..cut.min(w - shift) {
                after[row + (x + shift) as usize] = before.pixels[row + x as usize];
            }
            for x in 0..shift {
                let light = lights[(y * shift + x) as usize];
                let under = &mut after[row + x as usize];
                let left = 255 - (light >> 24);
                *under = [0, 8, 16]
                    .map(|at| (((light >> at) & 255) + ((*under >> at) & 255) * left / 255).min(255) << at)
                    .iter()
                    .sum();
            }
        }
    }
    let all = before.pixels.iter().chain(&after);
    let rgb = all.flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    (words, w, h * 2, rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_of_the_bar_is_told_from_one_opened_elsewhere() {
        let frame = ScreenRect::new(0, 28, 1920, 1052);
        let menu = |x, y| hangs_from_bar(ScreenRect::new(x, y, 690, 528), frame, 31, 1.0);
        assert!(menu(31, 55));
        assert!(menu(31, 60));
        assert!(!menu(31, 300), "at the pointer, in the app");
        assert!(!menu(2000, 55), "of a window beside it");
    }

    #[test]
    fn what_was_over_a_bar_before_it_was_seen_is_part_of_it() {
        let shown = |across, guessed| {
            let ink = vec![0xFF20_2124; 32];
            let sizes = (900, 32, 16, 755);
            let mut reading =
                Reading::kept(sizes, Room::Piece(60), false, false, ink.clone(), ink.clone(), ink);
            reading.across = across;
            Shown { reading, exact: false, guessed, answers: Answers::default() }
        };
        assert!(shown(None, false).is_news(400), "a palette that opened");
        assert!(shown(Some(300), false).is_news(400));
        assert!(!shown(Some(399), false).is_news(400));
        assert!(!shown(None, true).is_news(400), "the bar was only remembered");
    }

    /// Asks the app `now` and what is shown of it is `tall`: how far down its bar goes then.
    fn asked(picture: &Picture, answers: &mut Answers, tall: i32, (front, now): (bool, i32)) -> i32 {
        let ink = vec![0xFF19_1919; tall as usize];
        let sizes = (picture.width, tall, 22, picture.width - 137);
        let reading = Reading::kept(sizes, Room::Whole, false, false, ink.clone(), ink.clone(), ink);
        answers.take(front, now);
        let shown = Shown { reading, guessed: false, exact: true, answers: *answers };
        as_far_down(picture, (picture.width - 137, now), &shown, answers, 1.0)
    }

    /// A window with a list at its left, each part with a line of its own below its bar. The bar was
    /// 56 tall once, and is 44 since: the strip stayed over what is below it, with the colour of the
    /// other end behind the marbles, for as long as the window was there.
    #[test]
    fn a_strip_does_not_stay_over_what_is_below_the_line_of_a_bar() {
        use super::super::read::tests::Draw;

        let mut page = Draw::bar(1000, 140);
        page.fill(0, 0, 1000, 140, 0x191919);
        page.fill(0, 44, 1000, 45, 0x353535);
        page.fill(0, 0, 283, 140, 0x1F1F1F);
        page.fill(0, 47, 283, 48, 0x3A3A3A);
        page.fill(283, 0, 284, 140, 0x303030);
        page.fill(97, 17, 115, 27, 0xE0E0E0);
        page.fill(312, 17, 420, 27, 0xE0E0E0);
        for left in [880, 926, 972] {
            page.fill(left, 17, left + 10, 27, 0xC2C2C2);
        }
        // Even when it said so behind others and was not asked there since.
        let mut answers = Answers::default();
        answers.take(false, 56);
        let bottom = asked(&page.0, &mut answers, 56, (true, 44));
        assert_eq!(bottom, 44);
        let told = Told { buttons: Some((863, bottom)), exact: true, standard: false, many: true };
        let reading = read_bar(&page.0, told, 70, 1.0, None, |_| None).unwrap();
        assert_eq!((reading.height, reading.middle), (44, 22));
        assert_eq!(reading.left_ink, vec![0xFF1F_1F1F; 44], "its own colour, not that of the other end");
    }

    /// With no line below the bar only the app can tell that it is less tall now.
    #[test]
    fn a_strip_is_no_taller_than_the_app_still_says() {
        use super::super::read::tests::Draw;

        let plain = Draw::bar(1000, 140);
        let mut answers = Answers::default();
        assert_eq!(asked(&plain.0, &mut answers, 56, (true, 56)), 56);
        for _ in 0..2 {
            assert_eq!(asked(&plain.0, &mut answers, 56, (true, 44)), 44, "until it is shown so");
        }
        assert_eq!(asked(&plain.0, &mut answers, 44, (false, 44)), 44);
    }

    /// The Task Manager answers down to 42 behind others, and to 30 in front.
    #[test]
    fn a_bar_whose_buttons_answer_less_far_down_in_front_stays_as_tall() {
        use super::super::read::tests::Draw;

        let page = Draw::bar(1000, 42);
        let mut answers = Answers::default();
        assert_eq!(asked(&page.0, &mut answers, 42, (false, 42)), 42);
        for front in [true, true, false, true] {
            assert_eq!(asked(&page.0, &mut answers, 42, (front, if front { 30 } else { 42 })), 42);
        }
        // It was seen to go on further than its buttons say, and they never said anything else.
        let mut answers = Answers::default();
        assert_eq!(asked(&page.0, &mut answers, 42, (true, 30)), 42);
        assert_eq!(asked(&page.0, &mut answers, 42, (false, 30)), 42);
        assert_eq!(asked(&page.0, &mut answers, 60, (true, 30)), 30, "that is another bar");
    }

    #[test]
    fn a_standard_bar_ends_at_what_is_the_apps() {
        assert_eq!(end_of_standard(22, 23, 4), 23, "maximized");
        assert_eq!(end_of_standard(30, 31, 4), 31);
        assert_eq!(end_of_standard(30, 23, 4), 23, "never over the app");
        assert_eq!(end_of_standard(30, 51, 4), 30, "a menu is below it");
    }

    /// A bar read as the app showed a picture over all of its window was never set right: the line
    /// beside its list crosses where that bar would end, and was taken for something over it.
    #[test]
    fn a_bar_read_wrong_is_not_one_with_something_over_it() {
        use super::super::read::tests::{Draw, chat, light};

        let told = Told { buttons: Some((853, 22)), exact: false, standard: false, many: true };
        let shown = |height: i32, buttons: i32| {
            let ink = vec![0xFF2C_2D32; height as usize];
            let sizes = (1000, height, height / 2, buttons);
            let reading =
                Reading::kept(sizes, Room::Piece(42), false, false, ink.clone(), ink.clone(), ink);
            Shown { reading, exact: false, guessed: false, answers: Answers::default() }
        };
        for page in [chat(), light(chat())] {
            assert!(across(&page.0, 74, 1.0).is_some(), "the lines of the page");
            assert_eq!(came_over(&page.0, told, &shown(74, 954), 70, 1.0), None);
            assert_eq!(came_over(&page.0, told, &shown(22, 929), 70, 1.0), None);
        }
        // What is over a bar with its buttons in sight is still found.
        let mut palette: Draw = chat();
        palette.fill(300, 10, 760, 130, 0x50_5050);
        assert_eq!(came_over(&palette.0, told, &shown(22, 929), 70, 1.0), Some(300));
    }

    /// What is upright in a photo that is shown over all of the window looks like the sides of a palette.
    #[test]
    fn a_photo_over_all_of_a_window_is_not_over_its_bar() {
        use super::super::read::tests::{chat, photo};

        let told = Told { buttons: Some((853, 22)), exact: false, standard: false, many: true };
        let mut photo = photo();
        for x in [300, 700] {
            photo.fill(x, 8, x + 6, 140, 0xF0_F0F0);
        }
        assert!(across(&photo.0, 22, 1.0).is_some());
        let reading = read_bar(&chat().0, told, 70, 1.0, None, |_| None).unwrap();
        let shown = Shown { reading, exact: false, guessed: false, answers: Answers::default() };
        assert_eq!(came_over(&photo.0, told, &shown, 70, 1.0), None);
    }
}
