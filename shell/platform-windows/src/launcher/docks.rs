//! Where every Dock's glass is, for the launcher to grow out of, and on which display the
//! launcher is open, for that Dock to stay up under it. Each Dock has a thread of its own.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, FindWindowExW, GetClassNameW, GetWindowRect, GetWindowThreadProcessId,
    PostMessageW,
};
use windows::core::BOOL;

use crate::glass_menu::WM_APP_DISMISS_POPUP;
use crate::glass_menu::gpu::GlassTile;
use crate::menu_bar_window::BAR_CLASS;
use crate::window::DockWakeHandle;

/// The side of the display a Dock is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockSide {
    #[default]
    Bottom,
    Left,
    Right,
}

/// A Dock's pill, in screen pixels: `x`, `y`, width and height.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DockGlass {
    /// As it is drawn now: sliding in or out, or magnified.
    pub now: [f32; 4],
    /// Where it rests, shown and not magnified.
    pub rest: [f32; 4],
    pub corner_radius: f32,
    pub side: DockSide,
}

/// What the launcher does to its display at this moment. It and the Dock there draw it each in a
/// window of its own, from this one measure of it: one blur, and one piece of glass.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Pouring {
    /// How far everything behind the two is blurred (a deviation in pixels), and how much of it
    /// is drawn so.
    pub(crate) blur: f32,
    pub(crate) blurred: f32,
    /// The launcher's glass and the neck it hangs on, in screen pixels, and how far from each
    /// other they and the Dock run into one (`0`: they lie apart).
    pub(crate) body: GlassTile,
    pub(crate) neck: GlassTile,
    pub(crate) blend: f32,
    /// More of it comes with the next frame.
    pub(crate) moving: bool,
}

struct Docks {
    /// Each Dock, by the handle that wakes it, with its display and its glass.
    all: Vec<(DockWakeHandle, ScreenRect, DockGlass)>,
    open_on: Option<ScreenRect>,
    /// It stands on the Dock there, which stays up for it.
    on_dock: bool,
    /// The launcher's own window while it is open (`0`: none).
    window: isize,
    /// What it does there, from its first frame to its last.
    pouring: Option<(ScreenRect, Pouring)>,
}

static DOCKS: Mutex<Docks> = Mutex::new(Docks {
    all: Vec::new(),
    open_on: None,
    on_dock: false,
    window: 0,
    pouring: None,
});

fn docks() -> MutexGuard<'static, Docks> {
    DOCKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says on which display the Dock of `dock` is and where its glass is now. That Dock is woken
/// when the launcher opens or closes there.
pub fn publish_dock_glass(dock: DockWakeHandle, display: ScreenRect, glass: DockGlass) {
    let mut docks = docks();
    match docks.all.iter_mut().find(|(known, ..)| *known == dock) {
        Some(known) => *known = (dock, display, glass),
        None => docks.all.push((dock, display, glass)),
    }
}

/// The Dock of `dock` is gone.
pub fn forget_dock_glass(dock: DockWakeHandle) {
    docks().all.retain(|(known, ..)| *known != dock);
}

pub fn dock_glass_on(display: ScreenRect) -> Option<DockGlass> {
    docks()
        .all
        .iter()
        .find(|(_, at, _)| *at == display)
        .map(|(.., glass)| *glass)
}

/// Whether the launcher is open, on any display.
pub fn launcher_open() -> bool {
    docks().open_on.is_some()
}

/// Whether the launcher is open on the Dock of `display`, which stays up meanwhile. One that stands by
/// itself (`LauncherStyle::floats`) leaves the Dock to itself.
pub fn launcher_open_on(display: ScreenRect) -> bool {
    let docks = docks();
    docks.on_dock && docks.open_on == Some(display)
}

/// What the launcher does to the display at `(x, y)`: nothing when it is not there.
pub(crate) fn pouring_on((x, y): (i32, i32)) -> Pouring {
    let here = docks().pouring.filter(|(display, _)| display.contains(x, y));
    here.map_or_else(Pouring::default, |(_, pouring)| pouring)
}

/// Sends the launcher back into the Dock, or away at once for a panel to open in its place. It
/// may have lost the keyboard meanwhile (a game takes it back), so it is told by its window.
pub fn close_launcher(animated: bool) {
    let window = docks().window;
    if window != 0 {
        // SAFETY: Posts to the launcher's window, which may be gone (then it fails).
        let _ = unsafe {
            PostMessageW(
                Some(HWND(window as *mut c_void)),
                WM_APP_DISMISS_POPUP,
                WPARAM(usize::from(animated)),
                LPARAM(0),
            )
        };
    }
}

/// Keeps the launcher's window behind the Dock of `display` and the bars there: they are seen and
/// clicked over it, however the Dock grows under the pointer, and over what it blurs. Cheap when
/// it is there already, so it is asked for with every frame.
pub(crate) fn keep_behind_dock(window: isize, display: ScreenRect) {
    if window == 0 {
        return;
    }
    let dock = {
        let docks = docks();
        let here = docks.all.iter().find(|(_, at, _)| *at == display);
        here.map(|(dock, ..)| HWND(dock.0 as *mut c_void))
    };
    let mut fronts: Vec<HWND> = Vec::new();
    if let Some(dock) = dock {
        // The Dock is drawn in one window and pressed in another, both of its own thread.
        // SAFETY: The callback only runs during the call, with `fronts` alive.
        unsafe {
            let thread = GetWindowThreadProcessId(dock, None);
            let into = LPARAM(&raw mut fronts as isize);
            let _ = EnumThreadWindows(thread, Some(gather), into);
        }
        fronts.retain(|&front| front == dock || is_docks_own(front));
    }
    fronts.extend(bars_on(display));
    crate::z_order::put_behind(HWND(window as *mut c_void), &fronts);
}

/// The menu bars on `display`.
pub(crate) fn bars_on(display: ScreenRect) -> Vec<HWND> {
    let mut bars = Vec::new();
    let mut last = None;
    // SAFETY: Plain reads; a window that goes meanwhile only ends the walk.
    while let Ok(bar) = unsafe { FindWindowExW(None, last, BAR_CLASS, None) } {
        let mut at = RECT::default();
        // SAFETY: As above, into a rectangle of its own.
        let known = unsafe { GetWindowRect(bar, &mut at) }.is_ok();
        if known && display.contains((at.left + at.right) / 2, (at.top + at.bottom) / 2) {
            bars.push(bar);
        }
        last = Some(bar);
        if bars.len() > 16 {
            break;
        }
    }
    bars
}

unsafe extern "system" fn gather(window: HWND, into: LPARAM) -> BOOL {
    // SAFETY: `into` is the list `keep_behind_dock` waits with.
    unsafe { (*(into.0 as *mut Vec<HWND>)).push(window) };
    BOOL(1)
}

/// Whether `window` is one of a Dock's two, which are of one class.
pub(crate) fn is_docks_own(window: HWND) -> bool {
    let mut name = [0u16; 32];
    // SAFETY: Plain read into a buffer of its own.
    let len = unsafe { GetClassNameW(window, &mut name) };
    // SAFETY: The class name is a constant that ends in a zero.
    name[..len.max(0) as usize] == *unsafe { crate::window::DOCK_CLASS.as_wide() }
}

pub(crate) fn set_launcher_window(window: isize) {
    docks().window = window;
}

/// The launcher is open on a display while this lives.
pub(crate) struct OpenLauncher;

impl OpenLauncher {
    pub(crate) fn on(display: ScreenRect) -> Self {
        set_open(Some(display), true);
        Self
    }

    /// The same for one that stands by itself, away from the Dock.
    pub(crate) fn alone_on(display: ScreenRect) -> Self {
        set_open(Some(display), false);
        Self
    }
}

impl Drop for OpenLauncher {
    fn drop(&mut self) {
        set_open(None, false);
    }
}

/// The launcher's glass on a display, from its first frame to its last, going back in too.
pub(crate) struct PouringGlass(ScreenRect);

impl PouringGlass {
    pub(crate) fn on(display: ScreenRect) -> Self {
        Self(display)
    }

    /// Says how it is now. The Dock there is woken when it begins to move.
    pub(crate) fn publish(&self, now: Pouring) {
        self.set(Some(now));
    }

    fn set(&self, now: Option<Pouring>) {
        let wake = {
            let mut docks = docks();
            let before = docks.pouring.replace((self.0, now.unwrap_or_default()));
            if now.is_none() {
                docks.pouring = None;
            }
            let was = before.filter(|(at, _)| *at == self.0);
            let was = was.map_or_else(Pouring::default, |(_, pouring)| pouring);
            let now = now.unwrap_or_default();
            // While it moves the Dock asks by itself.
            let unseen = now != was && !was.moving;
            let dock = docks.all.iter().find(|(_, at, _)| *at == self.0);
            dock.filter(|_| unseen || (was.moving && !now.moving))
                .map(|(wake, ..)| *wake)
        };
        if let Some(wake) = wake {
            wake.wake();
        }
    }
}

impl Drop for PouringGlass {
    fn drop(&mut self) {
        self.set(None);
    }
}

fn set_open(display: Option<ScreenRect>, on_dock: bool) {
    let wakes: Vec<DockWakeHandle> = {
        let mut docks = docks();
        let before = std::mem::replace(&mut docks.open_on, display);
        docks.on_dock = on_dock;
        if display.is_none() {
            docks.window = 0;
        }
        docks
            .all
            .iter()
            .filter(|(_, at, _)| Some(*at) == before || Some(*at) == display)
            .map(|(wake, ..)| *wake)
            .collect()
    };
    for wake in wakes {
        wake.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_display_keeps_the_glass_of_its_own_dock() {
        // Displays no real Dock is on, as this state is the whole process's.
        let (one, other) = (
            ScreenRect::new(-9000, 0, 100, 100),
            ScreenRect::new(-8000, 0, 100, 100),
        );
        let glass = |x: f32| DockGlass {
            now: [x, 80.0, 50.0, 20.0],
            rest: [x, 70.0, 50.0, 20.0],
            corner_radius: 9.0,
            side: DockSide::Bottom,
        };
        // Handles that wake no window.
        let (first, second) = (DockWakeHandle(0), DockWakeHandle(4));
        publish_dock_glass(first, one, glass(1.0));
        publish_dock_glass(second, other, glass(2.0));
        publish_dock_glass(first, one, glass(3.0));
        assert_eq!(dock_glass_on(one), Some(glass(3.0)));
        assert_eq!(dock_glass_on(other), Some(glass(2.0)));
        // A Dock that moves to another display leaves nothing behind on its old one.
        let moved = ScreenRect::new(-7000, 0, 100, 100);
        publish_dock_glass(first, moved, glass(5.0));
        assert_eq!(dock_glass_on(one), None);
        assert_eq!(dock_glass_on(moved), Some(glass(5.0)));
        forget_dock_glass(first);
        assert_eq!(dock_glass_on(moved), None);

        assert!(!launcher_open_on(other));
        let open = OpenLauncher::on(other);
        assert!(launcher_open_on(other) && !launcher_open_on(one));
        // By itself it is open all the same, and holds no Dock up.
        drop(open);
        let open = OpenLauncher::alone_on(other);
        assert!(launcher_open() && !launcher_open_on(other));
        // Only the Dock on that display blurs what is behind it too, until the glass is back in.
        let glass = PouringGlass::on(other);
        let now = Pouring {
            blur: 18.0,
            blurred: 1.0,
            ..Pouring::default()
        };
        glass.publish(now);
        assert_eq!(pouring_on((other.x + 50, 90)), now);
        assert_eq!(pouring_on((one.x + 50, 90)), Pouring::default());
        drop(open);
        assert!(!launcher_open_on(other));
        assert_eq!(pouring_on((other.x + 50, 90)), now);
        drop(glass);
        assert_eq!(pouring_on((other.x + 50, 90)), Pouring::default());
        forget_dock_glass(second);
    }
}
