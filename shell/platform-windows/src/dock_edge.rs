//! What the Dock needs to hide and come back (`shell_core::dock_visibility`), all by events:
//!
//! - `EdgeTrigger`: an invisible strip along the Dock's edge of the screen that tells the Dock
//!   when the pointer comes onto it and when it leaves (`WM_APP_DOCK_EDGE`).
//! - `CoverWatch`: window events (front app, moves, minimize, show and hide) that may change
//!   what lies over the Dock or whether an app went full screen, coalesced into one
//!   `WM_APP_DOCK_COVER` until the Dock has looked.
//! - `full_screen_window` and `windows_cover`, the looks themselves. Full screen is decided for
//!   each display by itself (`shell_core::dock_visibility::full_screen_on`).
//!
//! Nothing polls: with the pointer away and no window moving, none of this runs.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_core::{DockPosition, ScreenRect};
use shell_core::dock_visibility::{FullScreenCandidate, covers_dock, full_screen_on};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWL_STYLE, GetWindowLongW, WS_CAPTION, WS_THICKFRAME, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_HIDE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EnumWindows, GA_ROOT, GWLP_USERDATA,
    GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, HWND_TOPMOST, IsIconic,
    IsZoomed, LWA_ALPHA, MA_NOACTIVATE, OBJID_WINDOW, PostMessageW, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::window_moves::{WindowMove, WindowMoves};
use crate::window_query;

/// The pointer came onto (`wParam` 1) or left (`wParam` 0) the Dock's edge strip.
pub const WM_APP_DOCK_EDGE: u32 = 0x8000 + 33;
/// Windows moved, appeared, went or came forward: look again at what covers the Dock.
pub const WM_APP_DOCK_COVER: u32 = 0x8000 + 34;

/// Not exported by the `windows` crate's `WindowsAndMessaging`.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// How thick the edge strip is, in physical pixels: the very edge, where a pushed pointer stops.
pub const EDGE_THICKNESS: i32 = 2;

/// The edge strip a hidden Dock comes back from along `position` (`Left`, `Bottom`, or `Right`)
/// of `anchor`.
pub fn edge_strip(anchor: ScreenRect, position: DockPosition) -> ScreenRect {
    match position {
        DockPosition::Bottom => ScreenRect::new(
            anchor.x,
            anchor.bottom() - EDGE_THICKNESS,
            anchor.width,
            EDGE_THICKNESS,
        ),
        DockPosition::Left => ScreenRect::new(anchor.x, anchor.y, EDGE_THICKNESS, anchor.height),
        DockPosition::Right => ScreenRect::new(
            anchor.right() - EDGE_THICKNESS,
            anchor.y,
            EDGE_THICKNESS,
            anchor.height,
        ),
    }
}

/// Whether the pointer sits within `band` pixels of `position`'s edge of `anchor` (on or off the
/// edge strip). A plain read of the cursor, made only when the Dock's hide rule runs.
pub fn pointer_near_edge(anchor: ScreenRect, band: i32, position: DockPosition) -> bool {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid output pointer.
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return false;
    }
    let band = band.max(EDGE_THICKNESS);
    match position {
        DockPosition::Bottom => {
            pt.x >= anchor.x
                && pt.x < anchor.right()
                && pt.y < anchor.bottom()
                && pt.y >= anchor.bottom() - band
        }
        DockPosition::Left => {
            pt.y >= anchor.y
                && pt.y < anchor.bottom()
                && pt.x >= anchor.x
                && pt.x < anchor.x + band
        }
        DockPosition::Right => {
            pt.y >= anchor.y
                && pt.y < anchor.bottom()
                && pt.x < anchor.right()
                && pt.x >= anchor.right() - band
        }
    }
}

struct TriggerState {
    target: HWND,
    tracking: bool,
}

/// An invisible strip along the Dock's edge: no activation, no drawing (one alpha level, so
/// Windows still hands it the pointer). Destroyed on drop.
pub struct EdgeTrigger {
    hwnd: HWND,
    rect: ScreenRect,
    shown: bool,
}

impl EdgeTrigger {
    /// A hidden strip that reports to the Dock window `target`.
    pub fn new(target: HWND) -> Option<Self> {
        // SAFETY: Registers this module's window class (idempotent) and creates the strip with
        // its state boxed into the creation parameter, freed on `WM_NCDESTROY`.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(trigger_proc),
                hInstance: module.into(),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: w!("MakoDockEdge"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let state = Box::into_raw(Box::new(TriggerState {
                target,
                tracking: false,
            }));
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("MakoDockEdge"),
                w!("Mako Dock Edge"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(module.into()),
                Some(state.cast()),
            );
            let Ok(hwnd) = hwnd else {
                drop(Box::from_raw(state));
                return None;
            };
            // Invisible, yet hit-testable: a fully transparent layered window lets clicks through.
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
            Some(Self {
                hwnd,
                rect: ScreenRect::default(),
                shown: false,
            })
        }
    }

    /// Puts the strip at `rect` (screen pixels), keeping whether it shows.
    pub fn place(&mut self, rect: ScreenRect) {
        if rect == self.rect {
            return;
        }
        self.rect = rect;
        // SAFETY: Moves this module's own window without activating it.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.width.max(1),
                rect.height.max(1),
                SWP_NOACTIVATE,
            )
        };
    }

    pub fn set_shown(&mut self, shown: bool) {
        if shown == self.shown {
            return;
        }
        self.shown = shown;
        // SAFETY: Shows or hides this module's own window without activating it.
        let _ = unsafe { ShowWindow(self.hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }

    /// Puts the strip back above the apps when Windows let one above it (`z_order`), and tells
    /// whether it had to: under an app it no longer feels the pointer, and the Dock it calls
    /// would never come back.
    pub fn keep_on_top(&self) -> bool {
        crate::z_order::keep_on_top(self.hwnd)
    }
}

impl Drop for EdgeTrigger {
    fn drop(&mut self) {
        // SAFETY: Destroys this module's own window; `WM_NCDESTROY` frees its state.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

unsafe extern "system" fn trigger_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` holds the `TriggerState` boxed at creation, until `WM_NCDESTROY`.
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TriggerState;
        if msg == WM_NCDESTROY {
            if !state.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state));
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let Some(state) = state.as_mut() else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        match msg {
            WM_MOUSEMOVE => {
                if !state.tracking {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    state.tracking = TrackMouseEvent(&mut track).is_ok();
                    let _ =
                        PostMessageW(Some(state.target), WM_APP_DOCK_EDGE, WPARAM(1), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                state.tracking = false;
                let _ = PostMessageW(Some(state.target), WM_APP_DOCK_EDGE, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            // Clicks on the very edge do nothing (the Dock comes back by resting there).
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// Out-of-context hooks call back on the thread that set them: the Dock's. Each Dock (one per
// display, each on its own thread) has its own of these.
thread_local! {
    static COVER: RefCell<Option<Arc<Cover>>> = const { RefCell::new(None) };
}

/// What a Dock's hooks and the windows that move (`WindowMoves`, on its own thread) share.
struct Cover {
    target: isize,
    pending: AtomicBool,
    /// A window is being dragged.
    moving: AtomicBool,
}

impl Cover {
    /// Asks the Dock to look, once until it has.
    fn changed(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        // SAFETY: Posts to the Dock's own window; a failed post clears the flag for the next.
        let posted = unsafe {
            PostMessageW(
                Some(window_query::hwnd(self.target)),
                WM_APP_DOCK_COVER,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            self.pending.store(false, Ordering::Release);
        }
    }
}

/// Window events that may change what covers the Dock, or whether an app is full screen. One
/// per thread (the Dock's); unhooked on drop.
pub struct CoverWatch {
    hooks: Vec<HWINEVENTHOOK>,
    moves: Option<WindowMoves>,
}

impl CoverWatch {
    /// Starts reporting to the Dock window `target` (`WM_APP_DOCK_COVER`).
    pub fn install(target: HWND) -> Self {
        let cover = Arc::new(Cover {
            target: target.0 as isize,
            pending: AtomicBool::new(false),
            moving: AtomicBool::new(false),
        });
        COVER.set(Some(Arc::clone(&cover)));
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let hooks = ranges
            .into_iter()
            .filter_map(|(min, max)| {
                // SAFETY: An out-of-context hook, called on this thread's message loop.
                let hook =
                    unsafe { SetWinEventHook(min, max, None, Some(cover_event), 0, 0, flags) };
                (!hook.is_invalid()).then_some(hook)
            })
            .collect();
        let moves = WindowMoves::watch(move |what| {
            // A drag: look once it ends instead of at every step.
            if matches!(what, WindowMove::Moved(_)) && !cover.moving.load(Ordering::Acquire) {
                cover.changed();
            }
        });
        Self { hooks, moves }
    }

    /// The Dock is looking now: the next event posts again.
    pub fn take_pending() {
        COVER.with_borrow(|cover| {
            if let Some(cover) = cover {
                cover.pending.store(false, Ordering::Release);
            }
        });
    }
}

impl Drop for CoverWatch {
    fn drop(&mut self) {
        self.moves = None;
        COVER.set(None);
        for hook in self.hooks.drain(..) {
            // SAFETY: Hooks set by `install` on this thread.
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}

unsafe extern "system" fn cover_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let Some(cover) = COVER.with_borrow(Clone::clone) else {
        return;
    };
    match event {
        EVENT_SYSTEM_MOVESIZESTART => {
            cover.moving.store(true, Ordering::Release);
            return;
        }
        EVENT_SYSTEM_MOVESIZEEND => cover.moving.store(false, Ordering::Release),
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {}
        _ => {
            if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.0.is_null() {
                return;
            }
            // SAFETY: Plain read; only top-level windows can cover the Dock.
            if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
                return;
            }
        }
    }
    cover.changed();
}

/// The window filling `monitor` full screen (a game, a video, a browser), if any: the app in
/// front when it does, or `previous` while it still does with something in front on another
/// display (a video left playing there while working on this one), Mako or the desktop. Only
/// `monitor` is asked about: a full-screen app on another display is none of its business.
pub fn full_screen_window(monitor: ScreenRect, previous: Option<isize>) -> Option<isize> {
    // SAFETY: Plain read.
    let front = unsafe { GetForegroundWindow() };
    let front = (!front.0.is_null() && !window_query::is_own_window(front) && !is_desktop(front))
        .then(|| full_screen_candidate(front))
        .flatten();
    let previous = previous.and_then(|raw| full_screen_candidate(window_query::hwnd(raw)));
    full_screen_on(monitor, front, previous)
}

/// The class of a window `full_screen_window` told of, for the log: its handle says nothing once
/// it is gone.
pub fn full_screen_class(window: Option<isize>) -> String {
    window.map(|raw| window_query::class_name(window_query::hwnd(raw))).unwrap_or_default()
}

/// What `full_screen_on` needs to know of `hwnd`: plain reads.
fn full_screen_candidate(hwnd: HWND) -> Option<FullScreenCandidate> {
    let rect = window_query::window_rect(hwnd)?;
    // SAFETY: Plain reads.
    let (minimized, maximized) = unsafe { (IsIconic(hwnd).as_bool(), IsZoomed(hwnd).as_bool()) };
    Some(FullScreenCandidate {
        id: hwnd.0 as isize,
        rect,
        // One that fills the display from being maximized still says it is, and has no frame
        // left.
        maximized: maximized && is_framed(hwnd),
        shown: window_query::alive(hwnd) && !minimized,
    })
}

/// Whether it has the frame of any window, shown or not.
fn is_framed(hwnd: HWND) -> bool {
    // SAFETY: Plain read.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    style & WS_CAPTION.0 == WS_CAPTION.0 && style & WS_THICKFRAME.0 != 0
}

/// Whether an app window lies over `area`, the Dock's place on screen: visible, not minimized,
/// not on another virtual desktop, not Mako's own.
pub fn windows_cover(area: ScreenRect) -> bool {
    struct Search {
        area: ScreenRect,
        found: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        // SAFETY: `lparam` is the `Search` below, alive for the whole enumeration.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        // SAFETY: Plain read.
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        let covers = window_query::is_app_window(hwnd)
            && !minimized
            && !window_query::is_own_window(hwnd)
            && !is_desktop(hwnd)
            && !window_query::is_cloaked(hwnd)
            && window_query::frame_rect(hwnd)
                .or_else(|| window_query::window_rect(hwnd))
                .is_some_and(|frame| covers_dock(frame, search.area));
        search.found = covers;
        (!covers).into()
    }
    let mut search = Search { area, found: false };
    // SAFETY: The callback only reads windows and writes `search`.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) };
    search.found
}

fn is_desktop(hwnd: HWND) -> bool {
    matches!(
        window_query::class_name(hwnd).as_str(),
        "Progman"
            | "WorkerW"
            | "MakoDesktopWindow"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edge_strip_is_the_last_rows_of_where_the_dock_sits() {
        let anchor = ScreenRect::new(-1920, 0, 1920, 1080);
        assert_eq!(
            edge_strip(anchor, DockPosition::Bottom),
            ScreenRect::new(-1920, 1078, 1920, EDGE_THICKNESS)
        );
        assert_eq!(
            edge_strip(anchor, DockPosition::Left),
            ScreenRect::new(-1920, 0, EDGE_THICKNESS, 1080)
        );
        assert_eq!(
            edge_strip(anchor, DockPosition::Right),
            ScreenRect::new(-EDGE_THICKNESS, 0, EDGE_THICKNESS, 1080)
        );
        // Above Windows' own taskbar, the strip follows the Dock up.
        let above_taskbar = ScreenRect::new(0, 0, 2560, 1392);
        assert_eq!(edge_strip(above_taskbar, DockPosition::Bottom).bottom(), 1392);
    }

    /// Every display, with whether it is the main one.
    fn displays() -> Vec<(ScreenRect, bool)> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
        unsafe extern "system" fn collect(
            monitor: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> windows::core::BOOL {
            // SAFETY: `data` is the `Vec` owned by the caller for the whole enumeration.
            let found = unsafe { &mut *(data.0 as *mut Vec<(ScreenRect, bool)>) };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `monitor` comes from the enumeration; `info` is a sized MONITORINFO.
            if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
                let r = info.rcMonitor;
                let rect = ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
                found.push((rect, info.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
            true.into()
        }
        let mut found = Vec::new();
        // SAFETY: The callback only writes into `found`, which outlives the call.
        let _ = unsafe {
            EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut found as isize))
        };
        found
    }

    /// Live, on the second display only: a borderless window over it, never activated, taken
    /// as the one that filled it before. The main display never hears of it.
    #[test]
    #[ignore = "puts a window over the second display"]
    fn full_screen_is_asked_for_each_display_live() {
        let all = displays();
        let (Some(&(main, _)), Some(&(second, _))) =
            (all.iter().find(|d| d.1), all.iter().find(|d| !d.1))
        else {
            eprintln!("one display: nothing to tell apart");
            return;
        };
        // SAFETY: A plain window of the system's own class, on this thread, destroyed below.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                second.x,
                second.y,
                second.width,
                second.height,
                None,
                None,
                None,
                None,
            )
        }
        .expect("test window");
        // SAFETY: Our own window, shown without taking the focus from anyone.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        let id = Some(hwnd.0 as isize);
        // The app in front, wherever the user is, keeps the second display only if it is there.
        // SAFETY: Plain read.
        let front = unsafe { GetForegroundWindow() };
        let front_there = window_query::window_rect(front)
            .is_some_and(|r| second.contains(r.x + r.width / 2, r.y + r.height / 2));
        let on_main = full_screen_window(main, id);
        let on_second = full_screen_window(second, id);
        // SAFETY: Moves our own window, still not activating it.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                second.x,
                second.y,
                second.width / 2,
                second.height / 2,
                SWP_NOACTIVATE,
            )
        };
        let after_leaving = full_screen_window(second, id);
        // SAFETY: Our own window.
        let _ = unsafe { DestroyWindow(hwnd) };
        let after_closing = full_screen_window(second, id);
        // The main display may have an app of its own full screen (a video there): never ours.
        assert_ne!(
            on_main, id,
            "a window over the second display hid the main one"
        );
        if !front_there {
            assert_eq!(
                on_second, id,
                "the second display missed its full-screen window"
            );
        }
        assert_eq!(
            after_leaving, None,
            "out of full screen, the display is free"
        );
        assert_eq!(after_closing, None, "closed, the display is free");
    }
}
