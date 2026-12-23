//! The windows Mako lays over another app's title bar, and what the pointer does on them.
//!
//! They belong to the app's window where it takes them, so that Windows keeps them over it. That
//! also joins the input of both, which is undone at once ([`part_input`]).

use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DWMSBT_MAINWINDOW, DWMSBT_NONE,
    DWMSBT_TABBEDWINDOW, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_TRANSITIONS_FORCEDISABLED,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND,
    DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute,
    DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWL_EXSTYLE,
    GetMessagePos, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId, HWND_TOP, IDC_ARROW, LWA_ALPHA, LoadCursorW, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOREDRAW, SWP_NOSENDCHANGING, SWP_NOZORDER,
    SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, WS_CHILD, WS_CLIPSIBLINGS,
    WS_EX_NOPARENTNOTIFY,
    MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SW_PARENTOPENING, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
    WINDOW_EX_STYLE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCACTIVATE, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SHOWWINDOW, WM_THEMECHANGED, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::home::Home;
use crate::gdi_dib::DibSurface;

/// Something that happened to one of these windows, handled after its message returned.
#[derive(Debug, Clone, Copy)]
pub(super) enum Seen {
    Pointer(Pointer),
    /// Colours, theme or displays changed.
    Look,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Pointer {
    pub surface: HWND,
    /// The mouse message, `WM_MOUSELEAVE` or `WM_CAPTURECHANGED`.
    pub message: u32,
    /// Where, on the screen.
    pub at: POINT,
    /// The buttons and keys held, as the message had them.
    pub held: usize,
}

// SAFETY: The handle in it is only a number to find the window by.
unsafe impl Send for Pointer {}

/// Where what happens to the windows goes, on whatever thread they live: to the one that made this,
/// in the order it happened.
#[derive(Clone)]
pub(super) struct Sink {
    seen: Arc<Mutex<Vec<Seen>>>,
    thread: u32,
}

thread_local! {
    static SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

impl Sink {
    pub fn new() -> Self {
        Self {
            seen: Arc::default(),
            // SAFETY: Plain read.
            thread: unsafe { GetCurrentThreadId() },
        }
    }

    /// Has the windows of this thread tell it.
    pub fn use_here(&self) {
        SINK.with(|sink| *sink.borrow_mut() = Some(self.clone()));
    }

    pub fn take(&self) -> Vec<Seen> {
        std::mem::take(&mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn push(what: Seen) {
    let Some(sink) = SINK.with(|sink| sink.borrow().clone()) else {
        return;
    };
    sink.seen.lock().unwrap_or_else(PoisonError::into_inner).push(what);
    // SAFETY: Plain read.
    if sink.thread != unsafe { GetCurrentThreadId() } {
        super::wake(sink.thread);
    }
}

/// What was seen, with moves that a later move on the same window, with the same buttons held, says
/// all of left out: as Windows does with the moves it still has. A mouse that tells where it is a
/// thousand times a second would otherwise have each one move a dragged window, which takes the app
/// longer, and the window would fall further behind with every one.
pub(super) fn coalesced(seen: Vec<Seen>) -> Vec<Seen> {
    let mut kept: Vec<Seen> = Vec::with_capacity(seen.len());
    for what in seen {
        if let (Some(Seen::Pointer(before)), Seen::Pointer(now)) = (kept.last(), &what)
            && before.message == WM_MOUSEMOVE
            && now.message == WM_MOUSEMOVE
            && (before.surface, before.held) == (now.surface, now.held)
        {
            kept.pop();
        }
        kept.push(what);
    }
    kept
}

/// Where a pointer that is not the real one is, in a run over real apps that may not move it.
#[cfg(test)]
pub(super) static VIRTUAL: Mutex<Option<POINT>> = Mutex::new(None);

/// A place packed as `GetMessagePos` packs it, left of the main display too.
fn screen_point(packed: u32) -> POINT {
    POINT {
        x: i32::from(packed as u16 as i16),
        y: i32::from((packed >> 16) as u16 as i16),
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // A press here leaves the app in charge of who is in front.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN
        | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            // Where the pointer was when it happened, on the screen: not from where this window is
            // now, which moves with the window that is dragged and is ahead of what is still to be
            // read of the mouse.
            // SAFETY: Plain read, of the message being handled.
            let at = screen_point(unsafe { GetMessagePos() });
            // A run over real apps that may not have the pointer is told where one would be.
            #[cfg(test)]
            let at = VIRTUAL.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or(at);
            push(Seen::Pointer(Pointer {
                surface: hwnd,
                message,
                at,
                held: wparam.0,
            }));
            return LRESULT(0);
        }
        WM_MOUSELEAVE | WM_CAPTURECHANGED => {
            let at = POINT::default();
            push(Seen::Pointer(Pointer {
                surface: hwnd,
                message,
                at,
                held: 0,
            }));
            return LRESULT(0);
        }
        // The window it belongs to is back. When it is shown is for the strip to say, as the app may
        // come back with a picture of it in between.
        WM_SHOWWINDOW if lparam.0 == SW_PARENTOPENING.0 as isize => return LRESULT(0),
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DISPLAYCHANGE => push(Seen::Look),
        _ => {}
    }
    // SAFETY: The default for everything else.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Painted by Mako. The pointer goes through where nothing is painted.
    Painted,
    /// Painted, and the pointer always goes through.
    Label,
    /// Shows a live piece of another window.
    Mirror,
    /// Shows what is behind it, blurred. The pointer always goes through.
    Veil,
    /// Inside of the app's window, over its bar, and not to be seen: it has the pointer there. To
    /// the app the pointer is then on its own window, and it does not take it for gone.
    Catcher,
}

/// What Windows draws behind a window that lets it: the wallpaper, dimmed, as it is at that very
/// place of the screen. Two windows with the same one have no seam between them, wherever they go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Backdrop {
    kind: i32,
    dark: i32,
    /// It loses its colour behind other windows.
    front: bool,
    /// The window under it has round corners.
    round: bool,
}

impl Backdrop {
    /// That of an app's window. One that shows what is behind the window is none of these: behind
    /// the strip that is the app.
    pub fn of(hwnd: HWND, front: bool, round: bool) -> Option<Self> {
        let read = |what: DWMWINDOWATTRIBUTE| {
            let mut value = 0i32;
            // SAFETY: Reads one number about the window.
            let read = unsafe {
                DwmGetWindowAttribute(hwnd, what, (&raw mut value).cast(), size_of::<i32>() as u32)
            };
            read.is_ok().then_some(value)
        };
        let kind = read(DWMWA_SYSTEMBACKDROP_TYPE)?;
        [DWMSBT_MAINWINDOW.0, DWMSBT_TABBEDWINDOW.0].contains(&kind).then(|| Self {
            kind,
            dark: i32::from(read(DWMWA_USE_IMMERSIVE_DARK_MODE).unwrap_or(0) != 0),
            front,
            round,
        })
    }
}

/// Parts the input of this thread from that of `owner`'s, which Windows joined as a window of this
/// one was made to belong to it. Joined, the app has its clicks and keys from a queue that Mako
/// shares, and where Mako runs as administrator and the app does not, Windows keeps from the app
/// what the mouse and the keyboard do: Parsec's own menu never opened. The window belongs to the
/// other as before, and each one made joins them once more.
///
/// # Safety
///
/// On the thread of a window that was just made with `owner`.
unsafe fn part_input(owner: HWND) {
    // SAFETY: Plain reads, and what is undone is of this thread. Where the two are of one thread,
    // or nothing was joined, nothing changes.
    unsafe {
        let (here, there) = (GetCurrentThreadId(), GetWindowThreadProcessId(owner, None));
        if there != 0 && there != here {
            let _ = AttachThreadInput(here, there, false);
        }
    }
}

/// One of those windows.
pub(super) struct Surface {
    hwnd: HWND,
    /// Where it lives, when not on the thread that uses it.
    home: Option<Arc<Home>>,
    /// Reusable GDI DIB section so animating marble frames never reallocate DC/bitmap per frame.
    dib: RefCell<Option<DibSurface>>,
}

impl Surface {
    /// One on this thread that belongs to nobody.
    pub fn new(kind: Kind) -> Option<Self> {
        let hwnd = Self::create(kind, None)?;
        Some(Self {
            hwnd,
            home: None,
            dib: RefCell::new(None),
        })
    }

    /// One at `home` that belongs to `owner`: it is over that, always. Windows does not let it with
    /// an app that runs as administrator, unless Mako does.
    pub fn of(owner: HWND, home: &Arc<Home>, kind: Kind) -> Option<Self> {
        let raw = owner.0 as isize;
        let made = home.ask(move || {
            Self::create(kind, Some(super::window(raw))).map(|hwnd| hwnd.0 as isize)
        });
        let hwnd = super::window(made??);
        Some(Self {
            hwnd,
            home: Some(Arc::clone(home)),
            dib: RefCell::new(None),
        })
    }

    /// The thread it lives on, when not on that of the strips.
    pub fn home(&self) -> Option<Arc<Home>> {
        self.home.clone()
    }

    /// One at `home` inside of `owner`'s window, over all else in it.
    pub fn inside(owner: HWND, home: &Arc<Home>) -> Option<Self> {
        Self::of(owner, home, Kind::Catcher)
    }

    /// The pointer goes through it, to what is under it, while it still shows what it does.
    pub fn let_through(&self) {
        self.there(|hwnd| {
            // SAFETY: Styles of our own window, and its opacity where it had none to keep.
            unsafe {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let layered = style & WS_EX_LAYERED.0 as isize != 0;
                let through = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | through);
                // What paints itself all at once keeps doing so.
                if !layered {
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                }
            }
        });
    }

    /// Puts one inside of `owner` over `rect` of the screen, over all else in it, or hides it.
    pub fn put_inside(&self, owner: HWND, rect: ScreenRect, show: bool) {
        let raw = owner.0 as isize;
        self.there(move |hwnd| {
            let flags = SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_NOREDRAW | SWP_NOSENDCHANGING;
            if !show {
                // SAFETY: Our own window.
                let _ = unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, flags | SWP_HIDEWINDOW) };
                return;
            }
            let mut corner = POINT { x: rect.x, y: rect.y };
            // SAFETY: A plain conversion, then our own window: the app may have put others of its
            // own over it since.
            unsafe {
                let _ = ScreenToClient(super::window(raw), &mut corner);
                let (w, h) = (rect.width.max(1), rect.height.max(1));
                let after = GetWindow(hwnd, GW_HWNDPREV).ok().map(|_| HWND_TOP);
                let order = if after.is_some() { flags } else { flags | SWP_NOZORDER };
                let _ = SetWindowPos(hwnd, after, corner.x, corner.y, w, h, order | SWP_SHOWWINDOW);
            }
        });
    }

    /// Does what only the thread it lives on can do with it.
    fn there(&self, what: impl FnOnce(HWND) + Send + 'static) {
        let raw = self.hwnd.0 as isize;
        match &self.home {
            Some(home) => home.tell(move || what(super::window(raw))),
            None => what(self.hwnd),
        }
    }

    /// Has all of the pointer until it is released.
    pub fn capture(&self) {
        // SAFETY: Our own window, on its thread.
        self.there(|hwnd| {
            unsafe { SetCapture(hwnd) };
        });
    }

    pub fn release(&self) {
        // SAFETY: Ends what `SetCapture` began, on the same thread.
        self.there(|_| {
            let _ = unsafe { ReleaseCapture() };
        });
    }

    fn create(kind: Kind, owner: Option<HWND>) -> Option<HWND> {
        static CLASS: OnceLock<bool> = OnceLock::new();
        let class = w!("MakoTitleStrip");
        // SAFETY: Our own module, class and window, destroyed when dropped on this thread.
        unsafe {
            let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let registered = *CLASS.get_or_init(|| {
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(wndproc),
                    hInstance: module,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: class,
                    ..Default::default()
                };
                RegisterClassExW(&wc) != 0
            });
            if !registered {
                return None;
            }
            let look: WINDOW_EX_STYLE = match kind {
                Kind::Painted => WS_EX_LAYERED,
                Kind::Label => WS_EX_LAYERED | WS_EX_TRANSPARENT,
                Kind::Mirror => WS_EX_NOREDIRECTIONBITMAP,
                Kind::Veil => WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                Kind::Catcher => WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
            };
            let (style, frame) = if kind == Kind::Catcher {
                (look | WS_EX_NOACTIVATE, WS_CHILD | WS_CLIPSIBLINGS)
            } else {
                (look | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, WS_POPUP)
            };
            let hwnd = CreateWindowExW(
                style,
                class,
                None,
                frame,
                0,
                0,
                1,
                1,
                owner,
                None,
                Some(module),
                None,
            )
            .ok()?;
            if let Some(owner) = owner {
                part_input(owner);
            }
            if kind == Kind::Catcher {
                // Seen by nobody, yet there for the pointer: what is not there at all lets it by.
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
            }
            if kind == Kind::Veil {
                // Until it is told how much of it is seen, one of this kind is not at all.
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
            let off = BOOL_TRUE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const off).cast(),
                size_of_val(&off) as u32,
            );
            Some(hwnd)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn hide(&self) {
        // SAFETY: Our own window.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Has Windows draw `backdrop` behind what it shows, or nothing.
    pub fn back(&self, backdrop: Option<Backdrop>) {
        self.there(move |hwnd| back(hwnd, backdrop));
    }

    /// Paints it with premultiplied pixels, at the size they have.
    pub fn paint(&self, pixels: &[u32], width: i32, height: i32) {
        self.paint_at(None, pixels, width, height);
    }

    /// The same, and puts it at a place of the screen in one step: no frame has it at one with the
    /// size it is to have at the other.
    pub fn paint_at(&self, at: Option<POINT>, pixels: &[u32], width: i32, height: i32) {
        if width <= 0 || height <= 0 || pixels.len() < (width * height) as usize {
            return;
        }
        let (w, h) = (width as u32, height as u32);
        let mut slot = self.dib.borrow_mut();
        if slot.as_ref().is_none_or(|d| d.width() != w || d.height() != h) {
            let Ok(created) = DibSurface::new(w, h) else {
                return;
            };
            *slot = Some(created);
        }
        let Some(dib) = slot.as_mut() else {
            return;
        };
        let count = (width * height) as usize;
        dib.pixels_mut()[..count].copy_from_slice(&pixels[..count]);
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: Our own window and a bitmap alive through the call.
        let _ = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                at.as_ref().map(std::ptr::from_ref),
                Some(&size),
                Some(dib.mem_dc()),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
    }

    /// Tells when the pointer goes away.
    pub fn watch_leave(&self) {
        // Tests point with messages: the pointer itself is elsewhere, and would leave at once. Not
        // in a run over real apps that points with it.
        #[cfg(test)]
        if !super::may_move_pointer() {
            return;
        }
        self.there(|hwnd| {
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: Our own window.
            let _ = unsafe { TrackMouseEvent(&mut event) };
        });
    }
}

fn back(hwnd: HWND, backdrop: Option<Backdrop>) {
    let set = |what: DWMWINDOWATTRIBUTE, value: i32| {
        // SAFETY: Sets one number about our own window.
        let _ = unsafe {
            DwmSetWindowAttribute(hwnd, what, (&raw const value).cast(), size_of::<i32>() as u32)
        };
    };
    let all = if backdrop.is_some() { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: all,
        cxRightWidth: all,
        cyTopHeight: all,
        cyBottomHeight: all,
    };
    // Only Windows itself cuts this at a corner: what a window says of its shape does not count for it.
    // The other three corners are cut as well, over a bar that looks the same.
    let round = backdrop.is_some_and(|backdrop| backdrop.round);
    let corner = if round { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
    set(DWMWA_WINDOW_CORNER_PREFERENCE, corner.0);
    set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
    // It is drawn as of a window in front or behind from when it is asked for, and no other time.
    set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE.0);
    // SAFETY: Our own window. The message is what tells Windows how to draw it, and no window is
    // active for it: `-1` has none of a frame drawn.
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &raw const margins);
        if let Some(Backdrop { dark, front, .. }) = backdrop {
            set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark);
            DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(front.into()), LPARAM(-1));
        }
    }
    if let Some(backdrop) = backdrop {
        set(DWMWA_SYSTEMBACKDROP_TYPE, backdrop.kind);
    }
}

const BOOL_TRUE: i32 = 1;

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: Destroyed once, on the thread that made it. It may have gone with its app.
        self.there(|hwnd| {
            let _ = unsafe { DestroyWindow(hwnd) };
        });
    }
}

/// A live piece of another app's window, shown in a [`Kind::Mirror`]. Windows draws it, so it
/// costs Mako no frame.
pub(super) struct Mirror {
    id: isize,
    /// Alternates, so that asking for the same thing again still draws it again.
    odd: bool,
}

impl Mirror {
    pub fn new(host: HWND, source: HWND) -> Option<Self> {
        // SAFETY: Two live windows; unregistered when dropped.
        let id = unsafe { DwmRegisterThumbnail(host, source) }.ok()?;
        Some(Self { id, odd: false })
    }

    /// Shows `from` of the source at `to` of the host. `whole` counts `from` from the corner of
    /// the window with its frame, rather than from its contents.
    pub fn show(&mut self, from: ScreenRect, to: ScreenRect, whole: bool) {
        let rect = |r: ScreenRect| RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        self.odd = !self.odd;
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: rect(to),
            rcSource: rect(from),
            opacity: if self.odd { 255 } else { 254 },
            fVisible: true.into(),
            fSourceClientAreaOnly: (!whole).into(),
        };
        // SAFETY: A registration of ours.
        let _ = unsafe { DwmUpdateThumbnailProperties(self.id, &properties) };
    }

}

impl Drop for Mirror {
    fn drop(&mut self) {
        // SAFETY: Registered by us, once.
        let _ = unsafe { DwmUnregisterThumbnail(self.id) };
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    use windows::Win32::UI::WindowsAndMessaging::{GA_PARENT, GW_OWNER, GetAncestor};

    use super::super::window;
    use super::*;

    /// Parsec, and any app that asks Windows what the mouse does, heard nothing of it with a strip
    /// over its window: Windows had joined its input to that of Mako, an administrator's. None of
    /// these windows is ever shown, and the focus here is that of a queue behind.
    #[test]
    fn a_strip_belongs_to_the_apps_window_and_leaves_its_input_alone() {
        let app = Home::start(Sink::new()).expect("the app's thread");
        let home = Arc::new(Home::start(Sink::new()).expect("the strip's thread"));
        let made = app.ask(|| Surface::create(Kind::Painted, None).map(|hwnd| hwnd.0 as isize));
        let raw = made.flatten().expect("the app's window");
        let joined = || {
            // SAFETY: The window is of that thread.
            app.ask(move || unsafe {
                let _ = SetFocus(None);
                let _ = SetFocus(Some(window(raw)));
            });
            // SAFETY: Plain read.
            home.ask(|| unsafe { GetFocus() }.0 as isize) == Some(raw)
        };
        assert!(!joined(), "two threads with nothing to do with each other");
        // SAFETY: A window that is never shown, gone on the thread that made it.
        let plain = home.ask(move || unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(window(raw)),
                None,
                None,
                None,
            )
            .map(|hwnd| hwnd.0 as isize)
        });
        let plain = plain.expect("an answer").expect("a window that belongs to the app's");
        assert!(joined(), "Windows joins them, or this measures nothing");
        // SAFETY: Made above on that thread.
        home.ask(move || unsafe { DestroyWindow(window(plain)) });
        assert!(!joined(), "and parts them with the window");
        for kind in [Kind::Painted, Kind::Mirror, Kind::Label, Kind::Veil, Kind::Catcher] {
            let Some(strip) = Surface::of(window(raw), &home, kind) else {
                // Windows makes it only for a program that says it knows of such windows inside of
                // others, as Mako's manifest does and that of the tests does not.
                assert_eq!(kind, Kind::Catcher, "a window of the strip");
                continue;
            };
            assert!(!joined(), "{kind:?}: the app's input is its own again");
            // SAFETY: Plain reads.
            let over = unsafe {
                if kind == Kind::Catcher {
                    GetAncestor(strip.hwnd(), GA_PARENT)
                } else {
                    GetWindow(strip.hwnd(), GW_OWNER).unwrap_or_default()
                }
            };
            assert_eq!(over, window(raw), "Windows still keeps it over the app");
        }
        // SAFETY: Made above on that thread.
        app.ask(move || unsafe { DestroyWindow(window(raw)) });
    }

    #[test]
    fn where_a_message_happened_is_read_left_of_and_above_the_main_display_too() {
        let packed = |x: i16, y: i16| u32::from(x as u16) | (u32::from(y as u16) << 16);
        assert_eq!(screen_point(packed(-1366, 14)), POINT { x: -1366, y: 14 });
        assert_eq!(screen_point(packed(1919, -20)), POINT { x: 1919, y: -20 });
        assert_eq!(screen_point(packed(0, 0)), POINT { x: 0, y: 0 });
    }

    #[test]
    fn moves_that_a_later_one_says_all_of_are_left_out() {
        let (bar, lights) = (HWND(std::ptr::without_provenance_mut(1)), HWND(std::ptr::without_provenance_mut(2)));
        let seen = |surface, message, x, held| {
            Seen::Pointer(Pointer { surface, message, at: POINT { x, y: 10 }, held })
        };
        let left = 1;
        let all = vec![
            seen(bar, WM_LBUTTONDOWN, 0, left),
            // A thousand a second while the window is dragged: only where it got to counts.
            seen(bar, WM_MOUSEMOVE, 2, left),
            seen(bar, WM_MOUSEMOVE, 4, left),
            seen(bar, WM_MOUSEMOVE, 6, left),
            // Each press and release stays where it was, with the move before it.
            seen(bar, WM_LBUTTONUP, 6, 0),
            seen(bar, WM_MOUSEMOVE, 8, 0),
            // Another window, or other buttons, are moves of their own.
            seen(lights, WM_MOUSEMOVE, 9, 0),
            seen(lights, WM_MOUSEMOVE, 10, left),
            Seen::Look,
            seen(lights, WM_MOUSEMOVE, 11, left),
        ];
        let kept: Vec<(u32, i32)> = coalesced(all)
            .into_iter()
            .filter_map(|what| match what {
                Seen::Pointer(pointer) => Some((pointer.message, pointer.at.x)),
                Seen::Look => None,
            })
            .collect();
        assert_eq!(
            kept,
            [
                (WM_LBUTTONDOWN, 0),
                (WM_MOUSEMOVE, 6),
                (WM_LBUTTONUP, 6),
                (WM_MOUSEMOVE, 8),
                (WM_MOUSEMOVE, 9),
                (WM_MOUSEMOVE, 10),
                (WM_MOUSEMOVE, 11),
            ]
        );
    }
}
