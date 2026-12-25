//! The window as it is seen while it is dragged by its bar.
//!
//! The display puts the pointer on the screen the moment the mouse tells of it. A window goes where
//! it is told only at the next frame Windows puts together, and only once its app has taken it there:
//! dragged by its bar, a window is always a step behind the pointer, with Mako or without.
//!
//! So while it is dragged the app's own window is made clear and goes along unseen, and what is seen
//! of it is drawn by Windows from it into a window of Mako's. That, the strip over it and a pointer
//! drawn by Mako, the real one hidden, go to where the pointer is in one step, for the same frame.
//! When the button is let go the app's window is put where it was let go and seen again, and this
//! goes.

// `#[cfg(all())] // DRAG-LOG` are switches for the drag log, flipped to `any()` to leave it out.
#![allow(clippy::non_minimal_cfg)]

use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmFlush, DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CURSORINFO, CreateWindowExW, DefWindowProcW, DeferWindowPos,
    DestroyWindow, EndDeferWindowPos, EnumWindows, GWL_EXSTYLE, GetCursorInfo, GetPropW,
    GetWindowLongPtrW, HWND_TOP, IsWindow, IsWindowVisible, RemovePropW, SWP_HIDEWINDOW, SWP_NOMOVE,
    SetPropW,
    LWA_ALPHA, RegisterClassW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowCursor, WINDOW_EX_STYLE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use super::ghost;
use crate::window_query::window_rect;

/// Kept with an app's window while it is clear, with its own extended style plus one: whatever
/// happens to Mako meanwhile, it is known what to give back. `shell-recovery.exe` gives it back
/// should Mako be gone, and Mako as it starts.
const MARK: PCWSTR = w!("MakoStandInClear");

pub(super) struct StandIn {
    target: HWND,
    /// Its own extended style, given back as it was.
    style: isize,
    window: HWND,
    thumbnail: isize,
    /// Where the visible frame of the app's window is within its window.
    inset: POINT,
    /// Mako's own over the window, each with where it is from the corner of the window's frame:
    /// they go along as they are, at every frame. Shown in this instead and kept out of sight
    /// meanwhile, each would cost nothing to take along; but Windows draws them wrong in it for a
    /// frame or two as they are moved back and seen again, however that is done.
    along: Vec<(HWND, POINT)>,
    /// The window the pointer is drawn in, and where its tip is in it.
    pointer: Option<(HWND, POINT)>,
    /// Where the frame is shown now.
    at: POINT,
    hidden: bool,
    /// Asks the app's window to follow, from a thread of its own.
    follower: Follower,
    /// When the button was let go: it is seen where it was let go until the app's window is there.
    let_go: Option<Instant>,
    /// For how many frames the app's window and Mako's own have been seen again under it.
    back: Option<u8>,
    /// Whether the app's own window was made clear: at the first frame after this was taken.
    clear: bool,
    /// Whether the app's own window was given back.
    app_back: bool,
}

impl StandIn {
    /// Puts it over `target`, whose visible frame is `frame`, right under `under`, the lowest of
    /// what Mako has over the window, with `ours`, those windows from the back to the front, shown
    /// in it. `None` where the app's window cannot be made clear, as one that is clear in places
    /// already: it is then dragged as ever.
    pub fn take(target: HWND, frame: ScreenRect, under: HWND, ours: &[HWND]) -> Option<Self> {
        // SAFETY: Reads of the app's window, and windows of this thread.
        unsafe {
            let style = GetWindowLongPtrW(target, GWL_EXSTYLE);
            if style & WS_EX_LAYERED.0 as isize != 0 {
                return None;
            }
            #[cfg(all())] // DRAG-LOG
            let c0 = Instant::now();
            let follower = Follower::start(target)?;
            let outer = window_rect(target)?;
            let inset = POINT { x: frame.x - outer.x, y: frame.y - outer.y };
            let window = make(target, frame)?;
            #[cfg(all())] // DRAG-LOG
            let c1 = Instant::now();
            let Ok(thumbnail) = DwmRegisterThumbnail(window, target) else {
                let _ = DestroyWindow(window);
                return None;
            };
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_RECTSOURCE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT { left: 0, top: 0, right: frame.width, bottom: frame.height },
                rcSource: RECT {
                    left: inset.x,
                    top: inset.y,
                    right: inset.x + frame.width,
                    bottom: inset.y + frame.height,
                },
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
            };
            let this = Self {
                target,
                style,
                window,
                thumbnail,
                inset,
                along: ours
                    .iter()
                    .filter(|part| IsWindowVisible(**part).as_bool())
                    .filter_map(|part| {
                        let now = window_rect(*part)?;
                        Some((*part, POINT { x: now.x - frame.x, y: now.y - frame.y }))
                    })
                    .collect(),
                pointer: None,
                at: POINT { x: frame.x, y: frame.y },
                hidden: false,
                follower,
                let_go: None,
                back: None,
                clear: false,
                app_back: false,
            };
            if DwmUpdateThumbnailProperties(thumbnail, &properties).is_err() {
                return None;
            }
            #[cfg(all())] // DRAG-LOG
            let c2 = Instant::now();
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER;
            let shown = SetWindowPos(window, Some(under), frame.x, frame.y, 0, 0, flags | SWP_NOSIZE);
            if shown.is_err() {
                return None;
            }
            #[cfg(all())] // DRAG-LOG
            {
                *TOOK.lock().unwrap() = format!(
                    "follower+make {} us, thumbnails {} us, show {} us",
                    (c1 - c0).as_micros(),
                    (c2 - c1).as_micros(),
                    c2.elapsed().as_micros()
                );
            }
            Some(this)
        }
    }

    /// The app's own window goes clear, Mako's own over it out of sight, and the pointer is the one
    /// drawn: from now what is seen of them is what this shows. At the first frame after it was
    /// taken, not as it is taken: seen a frame before the app's own goes, nothing of the window is
    /// missing for a frame, and with no frame between Windows goes on showing Mako's own where they
    /// were, out of sight as they are, for as long as the window is dragged. Waited for as it is
    /// taken, that frame would be one more before the window goes with the pointer.
    pub fn clear(&mut self) {
        if self.clear || self.let_go.is_some() {
            return;
        }
        self.clear = true;
        // SAFETY: The app's window, marked and made clear; then windows of this thread.
        unsafe {
            let kept = HANDLE(std::ptr::without_provenance_mut(self.style as usize + 1));
            if SetPropW(self.target, MARK, Some(kept)).is_err() {
                return;
            }
            // Out of sight, and seen in this only. Not moved off the display: Windows draws nothing
            // of them for this then, and goes on showing them where they were.
            SetWindowLongPtrW(self.target, GWL_EXSTYLE, self.style | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(self.target, COLORREF(0), 0, LWA_ALPHA);
            self.pointer = pointer();
            if self.pointer.is_some() && super::may_move_pointer() {
                ShowCursor(false);
                self.hidden = true;
            }
        }
    }

    /// Puts the frame of the window at `to`, with what of Mako's is over it and the pointer drawn at
    /// `pointer`, in one step; the app's own window follows unseen, as soon as it can.
    pub fn go(&mut self, to: POINT, pointer: POINT) {
        self.at = to;
        #[cfg(all())] // DRAG-LOG
        let started = Instant::now();
        let tip = self
            .pointer
            .map(|(window, hot)| (window, POINT { x: pointer.x - hot.x, y: pointer.y - hot.y }));
        let along = self.along.iter().map(|(window, by)| (*window, POINT { x: to.x + by.x, y: to.y + by.y }));
        let all = std::iter::once((self.window, to)).chain(along).chain(tip);
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: Windows of this thread, moved in one step.
        unsafe {
            let together = BeginDeferWindowPos(self.along.len() as i32 + 2).and_then(|batch| {
                all.clone().try_fold(batch, |batch, (window, at)| {
                    DeferWindowPos(batch, window, None, at.x, at.y, 0, 0, flags)
                })
            });
            match together.and_then(|batch| EndDeferWindowPos(batch)) {
                Ok(()) => {}
                Err(_) => {
                    for (window, at) in all {
                        let _ = SetWindowPos(window, None, at.x, at.y, 0, 0, flags);
                    }
                }
            }
        }
        #[cfg(all())] // DRAG-LOG
        let moved = Instant::now();
        self.follower.go(POINT { x: to.x - self.inset.x, y: to.y - self.inset.y });
        #[cfg(all())] // DRAG-LOG
        STEPS.lock().unwrap().push(((moved - started).as_micros(), moved.elapsed().as_micros()));
    }

    /// The button was let go where it is shown now. The app's window is asked there, after all it
    /// was asked before, and the pointer is the real one again at once, wherever it went meanwhile:
    /// it waits for nothing. What stood in for the window stays, where it was let go, until the
    /// app's own is there too: seen before, it would be seen where it was some moves before, and
    /// go there after.
    pub fn let_go(&mut self) {
        if self.let_go.is_some() {
            return;
        }
        self.let_go = Some(Instant::now());
        // Asked by the follower: asked from here, it could be done before what it asked, and the
        // window put back to one of those after.
        self.follower.land(self.home());
        if let Some((window, _)) = self.pointer.take() {
            // Kept for the next drag: making one takes longer than a frame.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW;
            // SAFETY: A window of this thread.
            let _ = unsafe { SetWindowPos(window, None, 0, 0, 0, 0, flags) };
        }
        if self.hidden {
            // SAFETY: Balances the hiding in `take`, on the same thread.
            unsafe { ShowCursor(true) };
            self.hidden = false;
        }
    }

    /// Whether the button was let go.
    pub fn is_let_go(&self) -> bool {
        self.let_go.is_some()
    }

    /// Looked at once a frame after it was let go: whether it may go now. Once the app's window is
    /// where it was let go, that and Mako's own over it are seen again, and this stays two frames
    /// more over them, showing the same: Windows takes a frame to show again what was out of sight,
    /// and gone at once this would leave the window without its strip for that frame.
    pub fn settle(&mut self) -> bool {
        let frame = match self.back {
            Some(frame) => frame,
            None if self.landed() => {
                #[cfg(all())] // DRAG-LOG
                {
                    let got = window_rect(self.target).map(|it| (it.x, it.y));
                    let waited = self.let_go.map_or(0, |at| at.elapsed().as_millis());
                    let to = self.home();
                    *LANDED.lock().unwrap() =
                        format!("landed after {waited} ms, asked ({}, {}), got {got:?}", to.x, to.y);
                }
                0
            }
            None => return false,
        };
        self.give_back();
        self.back = Some(frame.saturating_add(1));
        frame >= STAYS
    }

    /// Whether, let go, the app's window is where it was let go, or was waited for long enough, as
    /// one whose app keeps it off some places.
    fn landed(&self) -> bool {
        let home = self.home();
        let there = window_rect(self.target).is_some_and(|it| (it.x, it.y) == (home.x, home.y));
        there || self.let_go.is_some_and(|at| at.elapsed() >= LAND)
    }

    /// Where the app's window is to be for its frame to be where it is shown.
    fn home(&self) -> POINT {
        POINT { x: self.at.x - self.inset.x, y: self.at.y - self.inset.y }
    }

    /// The window it is seen in.
    pub fn window(&self) -> HWND {
        self.window
    }

    /// Where the frame of the window is shown.
    pub fn at(&self) -> POINT {
        self.at
    }
}

/// How long each step took to move Mako's windows, and to ask the app's, for the live tests.
#[cfg(all())] // DRAG-LOG
pub(super) static TOOK: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
#[cfg(all())] // DRAG-LOG
pub(super) static BEGAN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(all())] // DRAG-LOG
pub(super) static LANDED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(all())] // DRAG-LOG
pub(super) static STEPS: std::sync::Mutex<Vec<(u128, u128)>> = std::sync::Mutex::new(Vec::new());

/// A move the app's window was asked for: from where, and when.
#[derive(Clone, Copy)]
struct Asked {
    from: POINT,
    when: Instant,
}

/// How long an app is given to do what it was asked before it is asked again all the same, as one
/// that keeps its window from going there.
const ASK_AGAIN: Duration = Duration::from_millis(250);

impl Asked {
    /// Whether the window, now at `now`, has done it.
    fn done(&self, now: POINT) -> bool {
        let gone = (now.x, now.y) != (self.from.x, self.from.y);
        gone || self.when.elapsed() >= ASK_AGAIN
    }
}

/// How often the follower looks whether the app got to where it was asked, with nothing new.
const LOOK: Duration = Duration::from_millis(4);

/// How long the app's window is waited for, as the button is let go, to be where it was let go
/// before it is seen again.
const LAND: Duration = Duration::from_millis(250);

/// Asks the app's window, unseen, to go where its stand-in is, from a thread that has no window.
/// Asked from the thread of the strips, the app's moves are taken there one by one however they are
/// asked, and each frame waited for the app; asked at each frame, an app that takes longer than a
/// frame for each fell further and further behind, stopped drawing under them and was taken for
/// not answering. So it is asked again only once it did what it was last asked, and told only of
/// where it is to be then.
struct Follower {
    shared: Arc<Shared>,
}

struct Shared {
    wanted: Mutex<Wanted>,
    wake: Condvar,
}

#[derive(Default)]
struct Wanted {
    to: Option<POINT>,
    /// Let go: asked once more, to where it was let go, and no more.
    over: bool,
}

impl Follower {
    fn start(target: HWND) -> Option<Self> {
        let wanted = Mutex::new(Wanted::default());
        let shared = Arc::new(Shared { wanted, wake: Condvar::new() });
        let theirs = Arc::clone(&shared);
        let raw = target.0 as isize;
        // It goes when it sees it is over: nothing waits for it.
        std::thread::Builder::new()
            .name("mako-stand-in".into())
            .spawn(move || follow(super::window(raw), &theirs))
            .ok()?;
        Some(Self { shared })
    }

    /// Where the app's window is to be.
    fn go(&self, to: POINT) {
        self.shared.lock().to = Some(to);
        self.shared.wake.notify_one();
    }

    /// Asks it once more, to `to`, after all it was asked before, and no more.
    fn land(&self, to: POINT) {
        let mut wanted = self.shared.lock();
        wanted.to = Some(to);
        wanted.over = true;
        drop(wanted);
        self.shared.wake.notify_one();
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.shared.lock().over = true;
        self.shared.wake.notify_one();
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn follow(target: HWND, shared: &Shared) {
    let mut asked: Option<Asked> = None;
    let mut wanted = shared.lock();
    while !wanted.over {
        if let Some(to) = wanted.to {
            // Asked with the lock held: once it is over, nothing is asked after.
            ask(target, to, &mut asked);
        }
        wanted = match shared.wake.wait_timeout(wanted, LOOK) {
            Ok((wanted, _)) => wanted,
            Err(poisoned) => poisoned.into_inner().0,
        };
    }
    // Where it was let go, after anything asked before: the moves asked from here are done in
    // the order they were asked.
    if let Some(to) = wanted.to {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        // SAFETY: The app's window, moved without waiting for it.
        let _ = unsafe { SetWindowPos(target, None, to.x, to.y, 0, 0, flags) };
    }
}

/// Asks the window to go to `to`, unless it has still to do what it was last asked.
fn ask(target: HWND, to: POINT, asked: &mut Option<Asked>) {
    let Some(now) = window_rect(target).map(|it| POINT { x: it.x, y: it.y }) else {
        return;
    };
    if let Some(last) = *asked {
        if !last.done(now) {
            return;
        }
        *asked = None;
    }
    if (now.x, now.y) == (to.x, to.y) {
        return;
    }
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: The app's window, moved without waiting for it.
    let _ = unsafe { SetWindowPos(target, None, to.x, to.y, 0, 0, flags) };
    *asked = Some(Asked { from: now, when: Instant::now() });
}

/// For how many frames the stand-in stays over the window once that is seen again.
const STAYS: u8 = 2;

impl StandIn {
    /// The app's own window is seen again, under the stand-in. Once.
    fn give_back(&mut self) {
        if !self.clear || std::mem::replace(&mut self.app_back, true) {
            return;
        }
        // SAFETY: The app's window, given back its style.
        unsafe {
            let _ = SetLayeredWindowAttributes(self.target, COLORREF(0), 255, LWA_ALPHA);
            SetWindowLongPtrW(self.target, GWL_EXSTYLE, self.style);
            let _ = RemovePropW(self.target, MARK);
        }
    }
}

impl Drop for StandIn {
    /// The app's window is where its stand-in is and is seen again, and the stand-in goes.
    fn drop(&mut self) {
        // Let go now if it was not before, as when a drag ends with no button let go.
        self.let_go();
        let waited = self.back.is_some();
        self.give_back();
        // SAFETY: Windows and pictures of this thread.
        unsafe {
            if !waited {
                // Gone at once after all: the window is there before what stood in for it goes.
                let _ = DwmFlush();
            }
            let _ = DwmUnregisterThumbnail(self.thumbnail);
            // Kept for the next drag of this window: making one takes longer than a frame.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW;
            let _ = SetWindowPos(self.window, None, 0, 0, 0, 0, flags);
        }
    }
}

/// Makes a non-layered top-level window of another app temporarily invisible (`alpha = 0`), marked
/// with [`MARK`] so `shell-recovery.exe` and [`bring_back_all`] always restore it on crash.
/// Returns its original `GWL_EXSTYLE` when hidden, or `None` if it already uses `WS_EX_LAYERED`.
pub(crate) fn hide_clear(hwnd: HWND) -> Option<isize> {
    // SAFETY: Plain style read/write on a top-level window; original style is recorded in `MARK`.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style & WS_EX_LAYERED.0 as isize != 0 {
            return None;
        }
        let kept = HANDLE(std::ptr::without_provenance_mut(style as usize + 1));
        if SetPropW(hwnd, MARK, Some(kept)).is_err() {
            return None;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        Some(style)
    }
}

/// Restores a window hidden by [`hide_clear`] to full opacity and its original `GWL_EXSTYLE`.
pub(crate) fn show_clear(hwnd: HWND, style: isize) {
    // SAFETY: Reverses `hide_clear` using the saved extended style.
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        let _ = RemovePropW(hwnd, MARK);
    }
}

/// Gives back every window still clear from a drag of Mako's that never ended, as when Mako was
/// gone in the middle of one.
pub(super) fn bring_back_all() {
    unsafe extern "system" fn each(window: HWND, _: LPARAM) -> BOOL {
        // SAFETY: Reads, and the style kept with the window given back to it.
        unsafe {
            let kept = GetPropW(window, MARK).0 as usize;
            if kept != 0 {
                let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
                SetWindowLongPtrW(window, GWL_EXSTYLE, (kept - 1) as isize);
                let _ = RemovePropW(window, MARK);
            }
        }
        true.into()
    }
    // SAFETY: A callback that only touches the window it is given.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
}

/// The pointer as it is now, drawn in a window of this thread, already where it is.
///
/// # Safety
/// On the thread that keeps the windows.
unsafe fn pointer() -> Option<(HWND, POINT)> {
    unsafe {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        GetCursorInfo(&mut info).ok()?;
        if info.hCursor.is_invalid() {
            return None;
        }
        let cursor = info.hCursor.0 as isize;
        // The window of the drag before, with the same pointer still drawn in it, if there is one.
        let kept = KEPT.with_borrow(|kept| kept.pointer);
        let kept = kept.filter(|(window, drew, _)| *drew == cursor && IsWindow(Some(*window)).as_bool());
        let (window, hot) = match kept {
            Some((window, _, hot)) => (window, hot),
            None => {
                let drawn = ghost::draw(info.hCursor)?;
                let window = match KEPT.with_borrow(|kept| kept.pointer) {
                    Some((window, ..)) if IsWindow(Some(window)).as_bool() => window,
                    _ => ghost::make()?,
                };
                ghost::put(window, &drawn, POINT::default());
                KEPT.with_borrow_mut(|kept| kept.pointer = Some((window, cursor, drawn.hot)));
                (window, drawn.hot)
            }
        };
        let at = POINT { x: info.ptScreenPos.x - hot.x, y: info.ptScreenPos.y - hot.y };
        let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(window, Some(HWND_TOP), at.x, at.y, 0, 0, flags);
        Some((window, hot))
    }
}

/// What is kept from one drag to the next on the thread of the strips: a window takes longer than a
/// frame to make, and a drag begins the moment the button goes down.
#[derive(Default)]
struct Kept {
    /// The window the pointer is drawn in, the pointer drawn in it and where its tip is.
    pointer: Option<(HWND, isize, POINT)>,
    /// The window each app's window is seen in, by the app's window. One goes with its app's.
    seen_in: Vec<(HWND, HWND)>,
}

thread_local! {
    static KEPT: std::cell::RefCell<Kept> = std::cell::RefCell::default();
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: What any window does.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// A window the size of `frame` that Windows draws the app into, owned by it, so that it is in the
/// app's place among the windows, and that a press goes through.
///
/// # Safety
/// On the thread that keeps it.
unsafe fn make(owner: HWND, frame: ScreenRect) -> Option<HWND> {
    unsafe {
        // The one made for a drag of this window before, put where the window is now.
        let kept = KEPT.with_borrow_mut(|kept| {
            let there = |window: &HWND| IsWindow(Some(*window)).as_bool();
            kept.seen_in.retain(|(of, window)| there(of) && there(window));
            kept.seen_in.iter().find(|(of, _)| *of == owner).map(|(_, window)| *window)
        });
        if let Some(window) = kept {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(window, None, frame.x, frame.y, frame.width, frame.height, flags);
            return Some(window);
        }
        let instance = GetModuleHandleW(None).ok()?;
        let class = w!("MakoStandIn");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // Made once; again, it is there already.
        RegisterClassW(&wc);
        let ex: WINDOW_EX_STYLE =
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let window = CreateWindowExW(
            ex,
            class,
            None,
            WS_POPUP,
            frame.x,
            frame.y,
            frame.width,
            frame.height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        // Its corners as the app's window has them.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast::<c_void>(),
            size_of_val(&round) as u32,
        );
        KEPT.with_borrow_mut(|kept| kept.seen_in.push((owner, window)));
        Some(window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drags the window `MAKO_STAND_IN_TARGET` names across the second display by its stand-in,
    /// one frame at a time, as a drag does, and puts it back.
    #[test]
    #[ignore = "makes another app's window clear for a moment; run by hand on the second display"]
    fn stand_in_live() {
        let Some(raw) = std::env::var("MAKO_STAND_IN_TARGET")
            .ok()
            .and_then(|hex| isize::from_str_radix(hex.trim_start_matches("0x"), 16).ok())
        else {
            return;
        };
        let target = super::super::window(raw);
        let frame = crate::window_query::frame_rect(target).expect("a frame");
        let mut stand_in = StandIn::take(target, frame, HWND_TOP, &[]).expect("a stand-in");
        let start = POINT { x: frame.x, y: frame.y };
        let steps = std::env::var("MAKO_STAND_IN_STEPS").ok().and_then(|it| it.parse().ok());
        let steps: i32 = steps.unwrap_or(60);
        for step in 0..steps {
            let to = POINT { x: start.x + step * 177 / steps.max(1), y: start.y };
            stand_in.go(to, POINT { x: to.x + 300, y: to.y + 16 });
            // SAFETY: Waits for the next frame.
            let _ = unsafe { DwmFlush() };
        }
        drop(stand_in);
        let now = crate::window_query::frame_rect(target).expect("a frame");
        assert_eq!((now.x, now.y), (start.x + (steps - 1) * 177 / steps.max(1), start.y));
        // Back where it was.
        let outer = window_rect(target).expect("a window");
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: The app's window, put back.
        let back = outer.x - (steps - 1) * 177 / steps.max(1);
        let _ = unsafe { SetWindowPos(target, None, back, outer.y, 0, 0, flags) };
    }
}
