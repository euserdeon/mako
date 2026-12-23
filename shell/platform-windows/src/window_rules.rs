//! Mako's window rules on other apps' windows; `shell_core::window_rules` makes every choice.
//!
//! - **New windows open in the middle.** The tracker's WinEvent hook tells of every top-level
//!   window created (`EVENT_OBJECT_CREATE`) and shown (`EVENT_OBJECT_SHOW`, or uncloaked for the
//!   windows Windows keeps cloaked until they are drawn). The first time a window created while
//!   Mako runs is on screen, and it is an app's main window, it is moved to the middle of its
//!   display once, at the app's size or at Mako's, from a short-lived worker so that a busy app
//!   never holds the Dock up. Windows tells of a window only once it shows, and Mako reaches
//!   into no other app, so the move lands within its first frames, not before them. It is
//!   looked at twice more in the next half second: one the app keeps larger than asked is put in
//!   the middle at its own size, and one the app puts back where it saved it right after showing
//!   it is moved once more. From then on the window is the user's. Windows that were there
//!   before Mako started, or before the switch was turned on, are never touched.
//! - **One app at a time.** [`put_away_others`] minimizes the other apps' windows on a display.
//!   They leave at once, with no genie ([`leaves_quietly`]): the genie is drawn over everything,
//!   so every window put away, those hidden behind others too, would come to the front and pour
//!   into the Dock on top of the rest and of the app just opened.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shell_core::window_rules::{
    NewWindowFacts, NewWindowVerdict, OneAppWatch, OpenWindow, WindowPreferences,
    new_window_rect, new_window_verdict, windows_to_put_away,
};
use shell_core::{ScreenRect, WindowId, WindowInfo, should_show_in_dock};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SC_MINIMIZE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPlacement, SetWindowPos,
    ShowWindowAsync, WINDOWPLACEMENT, WM_SYSCOMMAND, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_THICKFRAME,
};
use windows::core::BOOL;

use crate::dpi::query_monitor_entry;
use crate::tiling::compensate_dwm_frame_rect;

/// Whether new windows are centered: read on every window Windows creates, so a lock-free flag.
static CENTER_NEW: AtomicBool = AtomicBool::new(false);
static PREFERENCES: Mutex<WindowPreferences> = Mutex::new(WindowPreferences {
    center_new: false,
    new_size: shell_core::NewWindowSize::App,
    size_percent: WindowPreferences::DEFAULT_SIZE_PERCENT,
    center_maximized: false,
    one_app: false,
    one_app_dock_only: false,
});

/// Windows created since the switch was on and not shown yet, and those being put in the middle.
static WINDOWS: Mutex<NewWindows> = Mutex::new(NewWindows {
    created: None,
    placing: None,
});

struct NewWindows {
    /// Created, not shown yet: when.
    created: Option<HashMap<isize, Instant>>,
    /// Being put in the middle, until when.
    placing: Option<HashMap<isize, Instant>>,
}

/// A window created and never shown is forgotten after this long (most are helpers that never
/// show), so the list stays short.
const CREATED_KEPT: Duration = Duration::from_secs(10 * 60);
const CREATED_MAX: usize = 1024;
/// When a placed window is looked at again.
const CHECKS: [Duration; 2] = [Duration::from_millis(120), Duration::from_millis(380)];
/// How long a window counts as being placed (the top bar's settling leaves it alone meanwhile).
const PLACING_FOR: Duration = Duration::from_millis(900);
/// The margin of `Ctrl+Alt+C` at 100%.
const GAP_PX: f32 = 8.0;
/// How far a new window steps off another one already in the middle, at 100%.
const CASCADE_PX: f32 = 24.0;

/// The preferences changed (or Mako started): what new windows and "one app at a time" do.
pub fn apply_preferences(prefs: WindowPreferences) {
    if let Ok(mut held) = PREFERENCES.lock() {
        *held = prefs;
    }
    CENTER_NEW.store(prefs.center_new, Ordering::Release);
    if !prefs.center_new
        && let Ok(mut windows) = WINDOWS.lock()
    {
        windows.created = None;
    }
}

fn preferences() -> WindowPreferences {
    PREFERENCES.lock().map(|held| *held).unwrap_or_default()
}

/// The tracker heard `event` about the top-level window `hwnd` (not a child window).
pub(crate) fn heard(event: u32, hwnd: HWND) {
    if !CENTER_NEW.load(Ordering::Acquire) {
        return;
    }
    let raw = hwnd.0 as isize;
    match event {
        EVENT_OBJECT_CREATE => remember_created(raw),
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => first_shown(hwnd),
        EVENT_OBJECT_DESTROY => {
            if let Ok(mut windows) = WINDOWS.lock() {
                if let Some(created) = windows.created.as_mut() {
                    created.remove(&raw);
                }
                if let Some(placing) = windows.placing.as_mut() {
                    placing.remove(&raw);
                }
            }
        }
        _ => {}
    }
}

fn remember_created(raw: isize) {
    let Ok(mut windows) = WINDOWS.lock() else {
        return;
    };
    let now = Instant::now();
    let created = windows.created.get_or_insert_with(HashMap::new);
    if created.len() >= CREATED_MAX {
        created.retain(|_, at| now.saturating_duration_since(*at) < CREATED_KEPT);
        if created.len() >= CREATED_MAX
            && let Some(oldest) = created.iter().min_by_key(|(_, at)| **at).map(|(raw, _)| *raw)
        {
            created.remove(&oldest);
        }
    }
    created.insert(raw, now);
}

/// Whether Mako is putting `hwnd` in the middle right now (nothing else should move it).
pub fn is_placing(raw: isize) -> bool {
    let now = Instant::now();
    WINDOWS.lock().is_ok_and(|windows| {
        windows
            .placing
            .as_ref()
            .and_then(|placing| placing.get(&raw))
            .is_some_and(|until| now < *until)
    })
}

fn first_shown(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    // SAFETY: Read-only queries on a window that may already be gone (then false).
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || is_cloaked(hwnd) {
        // Shown cloaked: it is drawn first and uncloaked once it is.
        return;
    }
    {
        let Ok(mut windows) = WINDOWS.lock() else {
            return;
        };
        let created = windows.created.as_mut().and_then(|created| created.remove(&raw));
        if created.is_none() {
            return;
        }
    }
    let Some((_, visible)) = window_rects(hwnd) else {
        return;
    };
    // SAFETY: Pure query for the display a window is on.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let display = query_monitor_entry(hmon).map_or(visible, |m| m.metrics.screen_rect);
    let prefs = preferences();
    let verdict = new_window_verdict(&read_facts(hwnd, visible, display), &prefs);
    if verdict == NewWindowVerdict::Leave {
        return;
    }
    if let Ok(mut windows) = WINDOWS.lock() {
        let now = Instant::now();
        let placing = windows.placing.get_or_insert_with(HashMap::new);
        placing.retain(|_, until| now < *until);
        placing.insert(raw, now + PLACING_FOR);
    }
    // Moving another app's window waits for that app: never on the Dock's thread.
    let spawned = std::thread::Builder::new()
        .name("mako-new-window".into())
        .spawn(move || place(raw, verdict, prefs));
    if spawned.is_err() {
        done_placing(raw);
    }
}

fn done_placing(raw: isize) {
    if let Ok(mut windows) = WINDOWS.lock()
        && let Some(placing) = windows.placing.as_mut()
    {
        placing.remove(&raw);
    }
}

/// What can be read of `hwnd` as it first shows.
fn read_facts(hwnd: HWND, visible: ScreenRect, display: ScreenRect) -> NewWindowFacts {
    // SAFETY: Read-only style, owner and state queries.
    let (style, ex_style, owned, minimized, maximized) = unsafe {
        (
            GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()),
            IsIconic(hwnd).as_bool(),
            IsZoomed(hwnd).as_bool(),
        )
    };
    let class = class_name(hwnd);
    NewWindowFacts {
        caption: style & WS_CAPTION.0 == WS_CAPTION.0,
        resizable: style & WS_THICKFRAME.0 != 0,
        minimizable: style & WS_MINIMIZEBOX.0 != 0,
        child: style & WS_CHILD.0 != 0,
        owned,
        tool: ex_style & WS_EX_TOOLWINDOW.0 != 0,
        no_activate: ex_style & WS_EX_NOACTIVATE.0 != 0,
        topmost: ex_style & WS_EX_TOPMOST.0 != 0,
        dialog_class: class == "#32770",
        shell_window: is_shell_or_mako(hwnd, &class),
        minimized,
        maximized,
        covers_display: visible.x <= display.x
            && visible.y <= display.y
            && visible.right() >= display.right()
            && visible.bottom() >= display.bottom(),
        pointer_held: pointer_held(),
        width: visible.width,
        height: visible.height,
    }
}

/// The classes of the Windows shell's own windows.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "ApplicationManager_DesktopShellWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
];

/// A window of the Windows shell, or of Mako (its classes and its programs).
fn is_shell_or_mako(hwnd: HWND, class: &str) -> bool {
    if SHELL_CLASSES.iter().any(|shell| class.eq_ignore_ascii_case(shell))
        || class.starts_with("Mako")
    {
        return true;
    }
    let mut pid = 0u32;
    // SAFETY: Writes the owning process id into a stack local.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    if pid == std::process::id() {
        return true;
    }
    crate::tracker::window_exe_path(hwnd).is_some_and(|path| {
        let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        name.to_ascii_lowercase().starts_with("mako")
    })
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: Fixed stack buffer passed with its exact length.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// A mouse button is down: something is being dragged.
fn pointer_held() -> bool {
    // SAFETY: Reads the button state; changes nothing.
    [VK_LBUTTON, VK_RBUTTON]
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: Reads a DWORD attribute into a stack local.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

fn rect_of(r: RECT) -> ScreenRect {
    ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// The window's outer rectangle, and the one seen on screen (without the invisible borders).
fn window_rects(hwnd: HWND) -> Option<(ScreenRect, ScreenRect)> {
    let mut outer = RECT::default();
    // SAFETY: Writes to a stack local.
    unsafe { GetWindowRect(hwnd, &mut outer) }.ok()?;
    let outer = rect_of(outer);
    let mut seen = RECT::default();
    // SAFETY: Reads a RECT attribute into a stack local.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut seen).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    let seen = if ok && seen.right > seen.left && seen.bottom > seen.top {
        rect_of(seen)
    } else {
        outer
    };
    Some((outer, seen))
}

/// Where `hwnd` goes now, `current` being where it is seen and `from_maximized` whether it
/// opened maximized. Also its display's work area.
fn target_for(
    hwnd: HWND,
    current: ScreenRect,
    from_maximized: bool,
    prefs: &WindowPreferences,
) -> Option<(ScreenRect, ScreenRect)> {
    // SAFETY: Pure query for the display a window is on.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let entry = query_monitor_entry(hmon)?;
    let scale = entry.metrics.dpi_scale.clamp(1.0, 2.5);
    let work = entry.metrics.work_area;
    let taken = windows_on(hmon, hwnd);
    let target = new_window_rect(
        work,
        current,
        prefs,
        from_maximized,
        (GAP_PX * scale).round() as i32,
        (CASCADE_PX * scale).round() as i32,
        &taken,
    );
    Some((target, work))
}

/// The other windows on screen on `hmon` with a title bar, as seen.
fn windows_on(hmon: HMONITOR, except: HWND) -> Vec<ScreenRect> {
    struct Search {
        hmon: HMONITOR,
        except: HWND,
        found: Vec<ScreenRect>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the `Search` below, alive for the whole enumeration.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        // SAFETY: Read-only queries.
        let wanted = unsafe {
            hwnd != search.except
                && IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0) == WS_CAPTION.0
                && MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == search.hmon
        };
        if wanted
            && !is_cloaked(hwnd)
            && let Some((_, seen)) = window_rects(hwnd)
        {
            search.found.push(seen);
        }
        BOOL(1)
    }
    let mut search = Search {
        hmon,
        except,
        found: Vec::new(),
    };
    // SAFETY: `search` outlives the synchronous enumeration.
    let _ = unsafe { EnumWindows(Some(each), LPARAM((&raw mut search) as isize)) };
    search.found
}

fn near(a: ScreenRect, b: ScreenRect) -> bool {
    (a.x - b.x).abs() <= 2
        && (a.y - b.y).abs() <= 2
        && (a.width - b.width).abs() <= 2
        && (a.height - b.height).abs() <= 2
}

/// Moves `hwnd` so that it is seen at `target`.
fn move_to(hwnd: HWND, target: ScreenRect) {
    let Some((outer, seen)) = window_rects(hwnd) else {
        return;
    };
    let pos = compensate_dwm_frame_rect(target, outer, seen);
    // SAFETY: Moves another app's top-level window, waiting for that app on this worker only.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            pos.x,
            pos.y,
            pos.width,
            pos.height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

/// Restores a window that opened maximized straight to `target` (its rectangle when not
/// maximized is in workspace coordinates: those of the main display's work area).
fn unmaximize_to(hwnd: HWND, target: ScreenRect) {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: `length` is set to the struct size.
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_err() {
        return;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` is set to the struct size.
    let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    // SAFETY: As above.
    let origin = if unsafe { GetMonitorInfoW(primary, &mut info) }.as_bool() {
        (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top)
    } else {
        (0, 0)
    };
    // Invisible borders on the sides and bottom, as Windows 11 draws them; corrected below.
    let border = window_rects(hwnd).map_or(7, |(outer, seen)| (seen.x - outer.x).clamp(0, 16));
    placement.rcNormalPosition = RECT {
        left: target.x - border - origin.0,
        top: target.y - origin.1,
        right: target.right() + border - origin.0,
        bottom: target.bottom() + border - origin.1,
    };
    placement.showCmd = SW_SHOWNOACTIVATE.0 as u32;
    placement.flags = Default::default();
    // SAFETY: Restores another app's window, waiting for that app on this worker only.
    let _ = unsafe { SetWindowPlacement(hwnd, &placement) };
    if window_rects(hwnd).is_some_and(|(_, seen)| !near(seen, target)) {
        move_to(hwnd, target);
    }
}

/// The worker: puts `raw` in the middle, then looks at it twice more.
fn place(raw: isize, verdict: NewWindowVerdict, prefs: WindowPreferences) {
    let hwnd = HWND(raw as *mut c_void);
    let first = window_rects(hwnd).and_then(|(_, seen)| {
        let from_maximized = verdict == NewWindowVerdict::Unmaximize;
        target_for(hwnd, seen, from_maximized, &prefs)
    });
    let Some((mut target, work)) = first else {
        done_placing(raw);
        return;
    };
    if verdict == NewWindowVerdict::Unmaximize {
        unmaximize_to(hwnd, target);
    } else {
        move_to(hwnd, target);
    }
    let mut moves_left = 2;
    for wait in CHECKS {
        std::thread::sleep(wait);
        // SAFETY: Read-only state queries.
        let gone_or_taken = unsafe {
            !IsWindow(Some(hwnd)).as_bool() || IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool()
        };
        if gone_or_taken || pointer_held() {
            break;
        }
        let Some((_, seen)) = window_rects(hwnd) else {
            break;
        };
        if near(seen, target) {
            continue;
        }
        if moves_left == 0 {
            break;
        }
        moves_left -= 1;
        let kept_place = (seen.x - target.x).abs() <= 2 && (seen.y - target.y).abs() <= 2;
        let next = if kept_place {
            // It keeps another size than asked (a smallest or largest size of its own): the
            // middle of the same place, at its size.
            let w = seen.width.min(work.width);
            let h = seen.height.min(work.height);
            ScreenRect::new(
                (target.x + (target.width - w) / 2).clamp(work.x, work.right() - w),
                (target.y + (target.height - h) / 2).clamp(work.y, work.bottom() - h),
                w,
                h,
            )
        } else {
            // The app moved it right after showing it (back where it saved it): once more.
            match target_for(hwnd, seen, false, &prefs) {
                Some((next, _)) => next,
                None => break,
            }
        };
        move_to(hwnd, next);
        target = next;
    }
    done_placing(raw);
}

// ---- One app at a time ---------------------------------------------------------------------

/// The app in front, followed from every window snapshot (and from every Dock, on its thread).
static ONE_APP: Mutex<Option<OneAppWatch>> = Mutex::new(None);

/// A click in the Dock on `app`, which `minimizes` it when it was in front. Otherwise the others
/// are put away: now if it is in front already, or when it comes forward.
pub fn dock_clicked(app: &str, minimizes: bool, windows: &[WindowInfo], shell_pid: u32) {
    if let Ok(mut watch) = ONE_APP.lock() {
        watch
            .get_or_insert_with(OneAppWatch::default)
            .dock_clicked(app, minimizes, Instant::now());
    }
    if !minimizes {
        front_may_have_changed(windows, shell_pid);
    }
}

/// A new window snapshot: when another app came forward (and "one app at a time" is on), the
/// other apps' windows on its display are minimized. Returns how many.
pub fn front_may_have_changed(windows: &[WindowInfo], shell_pid: u32) -> usize {
    let Some(front) = windows.iter().find(|w| {
        w.is_focused
            && w.is_visible
            && !w.is_minimized
            && !w.is_cloaked
            && (should_show_in_dock(w, shell_pid)
                // A dialog of an app in front: the app is.
                || (w.has_owner && w.pid != shell_pid && !w.is_tool_window && !w.is_bare_popup))
    }) else {
        return 0;
    };
    let prefs = preferences();
    let display = display_of(front.id);
    let act = ONE_APP.lock().is_ok_and(|mut watch| {
        watch
            .get_or_insert_with(OneAppWatch::default)
            .front(&front.app_id, display, &prefs, Instant::now())
    });
    if act {
        put_away_others(&front.app_id, display, windows, shell_pid)
    } else {
        0
    }
}

/// The windows "one app at a time" is putting away, and when each was asked to go.
static LEAVING: Mutex<Leaving> = Mutex::new(Leaving(Vec::new()));

/// How long a window put away has to minimize (a busy app takes its time); later than this, it is
/// the user minimizing it.
const LEAVING_FOR: Duration = Duration::from_secs(3);

struct Leaving(Vec<(isize, Instant)>);

impl Leaving {
    fn add(&mut self, raw: isize, now: Instant) {
        self.0.retain(|(other, at)| *other != raw && now.duration_since(*at) < LEAVING_FOR);
        self.0.push((raw, now));
    }

    fn has(&self, raw: isize, now: Instant) -> bool {
        self.0
            .iter()
            .any(|(other, at)| *other == raw && now.duration_since(*at) < LEAVING_FOR)
    }

    fn back(&mut self, raw: isize) {
        self.0.retain(|(other, _)| *other != raw);
    }
}

/// Whether a window now minimizing is one put away for another app, so it goes with no genie.
pub(crate) fn leaves_quietly(raw: isize) -> bool {
    LEAVING.lock().is_ok_and(|leaving| leaving.has(raw, Instant::now()))
}

/// A window came back: minimized again, it has its genie.
pub(crate) fn came_back(raw: isize) {
    if let Ok(mut leaving) = LEAVING.lock() {
        leaving.back(raw);
    }
}

/// The display `id` is on.
pub fn display_of(id: WindowId) -> isize {
    // SAFETY: Pure query; a window already gone gives the nearest display.
    unsafe { MonitorFromWindow(HWND(id.0 as usize as *mut c_void), MONITOR_DEFAULTTONEAREST) }.0
        as isize
}

/// Minimizes the other apps' windows on `display`, `app` having come forward there. Returns how
/// many were asked to.
pub fn put_away_others(app: &str, display: isize, windows: &[WindowInfo], shell_pid: u32) -> usize {
    let open: Vec<OpenWindow<'_>> = windows
        .iter()
        .map(|w| {
            let listed = should_show_in_dock(w, shell_pid);
            let hwnd = HWND(w.id.0 as usize as *mut c_void);
            let (display, minimizable) = if listed && !w.is_minimized {
                // SAFETY: Read-only style query.
                let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
                (display_of(w.id), style & WS_MINIMIZEBOX.0 != 0)
            } else {
                (0, false)
            };
            OpenWindow {
                id: w.id,
                app: &w.app_id,
                display,
                listed,
                minimized: w.is_minimized,
                topmost: w.is_topmost,
                minimizable,
            }
        })
        .collect();
    let away = windows_to_put_away(app, display, &open);
    for id in &away {
        minimize_in_place(HWND(id.0 as usize as *mut c_void));
    }
    away.len()
}

/// Minimizes a window that is not in front, leaving the keyboard where it is.
fn minimize_in_place(hwnd: HWND) {
    // SAFETY: Queues the request and never waits on the app; a stale HWND just fails.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return;
        }
        // Before it is asked to go: the animations hear of it from another thread.
        if let Ok(mut leaving) = LEAVING.lock() {
            leaving.add(hwnd.0 as isize, Instant::now());
        }
        if !ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE).as_bool() {
            // An app running as administrator takes only the taskbar's request.
            let _ = PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_MINIMIZE as usize),
                LPARAM(0),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW,
        PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    };

    use super::*;

    static CHILD_PID: AtomicU32 = AtomicU32::new(0);
    static FOUND: Mutex<Option<isize>> = Mutex::new(None);

    unsafe extern "system" fn hook(
        _: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _: u32,
        _: u32,
    ) {
        if id_object != OBJID_WINDOW.0 || id_child != 0 {
            return;
        }
        let mut pid = 0u32;
        // SAFETY: Writes the owning process id into a stack local.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
        if pid == 0 || pid != CHILD_PID.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: Read-only style query.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if style & WS_CHILD.0 != 0 {
            return;
        }
        if event == EVENT_OBJECT_SHOW
            && let Ok(mut found) = FOUND.lock()
        {
            found.get_or_insert(hwnd.0 as isize);
        }
        heard(event, hwnd);
    }

    fn pump_for(time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            let mut msg = MSG::default();
            // SAFETY: Delivers this thread's out-of-context WinEvents.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            // SAFETY: Sleeps until a message comes, as the Dock's thread does, or 20 ms went by.
            unsafe {
                MsgWaitForMultipleObjectsEx(None, 20, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }

    /// On screen, on the second display only (left of the main one), with a window of a process
    /// of its own that never takes the keyboard: it opens larger than that display allows, and
    /// is put in the middle at the share that fits it. Run with
    /// `cargo test -p platform-windows --lib window_rules::tests::live -- --ignored`.
    #[test]
    #[ignore = "opens a window on the second display"]
    fn live_new_window_is_centered_at_the_size_of_a_small_display() {
        let Some(second) = crate::dpi::all_monitors_metrics()
            .into_iter()
            .find(|m| !m.is_primary && m.metrics.screen_rect.x < 0)
        else {
            eprintln!("no second display on the left: nothing to see");
            return;
        };
        let screen = second.metrics.screen_rect;
        let work = second.metrics.work_area;
        apply_preferences(WindowPreferences {
            center_new: true,
            ..WindowPreferences::default()
        });
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition \
             'public class QuietForm : System.Windows.Forms.Form {{ \
              protected override bool ShowWithoutActivation {{ get {{ return true; }} }} }}'; \
             $f = New-Object QuietForm; $f.Text = 'Live test'; \
             $f.StartPosition = 'Manual'; \
             $f.Location = New-Object System.Drawing.Point({}, {}); \
             $f.Size = New-Object System.Drawing.Size({}, {}); \
             $t = New-Object System.Windows.Forms.Timer; $t.Interval = 5000; \
             $t.add_Tick({{ $f.Close() }}); $t.Start(); \
             [System.Windows.Forms.Application]::Run($f)",
            screen.x + 10,
            screen.y + 30,
            screen.width - 40,
            screen.height - 60
        );
        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .spawn()
            .expect("powershell");
        CHILD_PID.store(child.id(), Ordering::Release);
        // SAFETY: Out-of-context hook on this thread, removed below.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_UNCLOAKED,
                None,
                Some(hook),
                child.id(),
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        let started = Instant::now();
        while FOUND.lock().unwrap().is_none() && started.elapsed() < Duration::from_secs(20) {
            pump_for(Duration::from_millis(50));
        }
        pump_for(Duration::from_millis(900));
        // SAFETY: Removes the hook made above.
        let _ = unsafe { UnhookWinEvent(hook) };
        let found = *FOUND.lock().unwrap();
        let seen = found.and_then(|raw| window_rects(HWND(raw as *mut c_void)));
        let _ = child.kill();
        let _ = child.wait();
        let (_, seen) = seen.expect("the window showed");
        eprintln!("work area {work:?}, window seen at {seen:?}");
        let gap = (GAP_PX * second.metrics.dpi_scale.clamp(1.0, 2.5)).round() as i32;
        let inner_w = work.width - gap * 2;
        let inner_h = work.height - gap * 2;
        assert!((seen.width - (inner_w as f32 * 0.72).round() as i32).abs() <= 2, "{seen:?}");
        assert!((seen.height - (inner_h as f32 * 0.78).round() as i32).abs() <= 2, "{seen:?}");
        let left = seen.x - work.x;
        let right = work.right() - seen.right();
        let top = seen.y - work.y;
        let bottom = work.bottom() - seen.bottom();
        assert!((left - right).abs() <= 2 && (top - bottom).abs() <= 2, "{seen:?} in {work:?}");
    }

    #[test]
    fn windows_put_away_go_with_no_genie_until_they_come_back() {
        let now = Instant::now();
        let mut leaving = Leaving(Vec::new());
        leaving.add(1, now);
        leaving.add(2, now);
        assert!(leaving.has(1, now) && leaving.has(2, now), "all of them, not only the last");
        assert!(!leaving.has(3, now), "one the user minimizes meanwhile has its genie");
        leaving.back(1);
        assert!(!leaving.has(1, now), "brought back, then minimized by the user");
        assert!(leaving.has(2, now));
        let later = now + LEAVING_FOR;
        assert!(!leaving.has(2, later), "it never minimized: the next time is the user's");
        leaving.add(3, later);
        assert_eq!(leaving.0.len(), 1, "the old ones are forgotten");
    }

    /// A quiet window of a process of its own at `x`, `y`, closed after 12 s at most.
    fn quiet_window(title: &str, x: i32, y: i32, topmost: bool) -> std::process::Child {
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition \
             'public class QuietForm : System.Windows.Forms.Form {{ \
              protected override bool ShowWithoutActivation {{ get {{ return true; }} }} }}'; \
             $f = New-Object QuietForm; $f.Text = '{title}'; $f.StartPosition = 'Manual'; \
             $f.Location = New-Object System.Drawing.Point({x}, {y}); \
             $f.Size = New-Object System.Drawing.Size(420, 300); \
             if ({}) {{ \
              Add-Type -Namespace Q -Name W -MemberDefinition \
              '[DllImport(\"user32.dll\")] public static extern bool SetWindowPos(System.IntPtr h, \
              System.IntPtr a, int x, int y, int w, int c, uint f);'; \
              $f.add_Shown({{ [void][Q.W]::SetWindowPos($f.Handle, -1, 0, 0, 0, 0, 0x13) }}) }}; \
             $t = New-Object System.Windows.Forms.Timer; $t.Interval = 12000; \
             $t.add_Tick({{ $f.Close() }}); $t.Start(); \
             [System.Windows.Forms.Application]::Run($f)",
            if topmost { "$true" } else { "$false" },
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .spawn()
            .expect("powershell")
    }

    /// On screen, on the second display only, with three quiet windows of this test's own; no
    /// other window is given to the rule, so none of the user's can be minimized. Run with
    /// `cargo test -p platform-windows --lib window_rules::tests::live_one -- --ignored`.
    #[test]
    #[ignore = "opens windows on the second display"]
    fn live_one_app_at_a_time_minimizes_only_the_other_app() {
        use shell_ports::WindowTracker;

        let Some(second) = crate::dpi::all_monitors_metrics()
            .into_iter()
            .find(|m| !m.is_primary && m.metrics.screen_rect.x < 0)
        else {
            eprintln!("no second display on the left: nothing to see");
            return;
        };
        let work = second.metrics.work_area;
        let names = ["one-app front", "one-app other", "one-app pinned"];
        let mut children: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| quiet_window(name, work.x + 20 + 440 * i as i32, work.y + 60, i == 2))
            .collect();
        let mine = |children: &[std::process::Child]| -> Vec<WindowInfo> {
            let pids: Vec<u32> = children.iter().map(std::process::Child::id).collect();
            let mut found: Vec<WindowInfo> = crate::tracker::Win32WindowTracker
                .list_windows()
                .unwrap_or_default()
                .into_iter()
                .filter(|w| pids.contains(&w.pid) && names.contains(&w.title.as_str()))
                .collect();
            for w in &mut found {
                // Same program, so told apart by title; the first counts as in front.
                w.app_id = w.title.clone();
                w.is_focused = w.title == names[0];
            }
            found
        };
        let started = Instant::now();
        let mut windows = mine(&children);
        while (windows.len() < 3 || !windows.iter().any(|w| w.is_topmost))
            && started.elapsed() < Duration::from_secs(9)
        {
            std::thread::sleep(Duration::from_millis(100));
            windows = mine(&children);
        }
        let shell = std::process::id();
        let minimized = |children: &[std::process::Child]| -> Vec<String> {
            std::thread::sleep(Duration::from_millis(500));
            let mut titles: Vec<String> = mine(children)
                .into_iter()
                .filter(|w| w.is_minimized)
                .map(|w| w.title)
                .collect();
            titles.sort();
            titles
        };
        apply_preferences(WindowPreferences {
            one_app: true,
            one_app_dock_only: true,
            ..WindowPreferences::default()
        });
        // The click that minimizes the app in front leaves the others; one that opens it does not.
        dock_clicked(names[0], true, &windows, shell);
        let after_minimizing_click = minimized(&children);
        dock_clicked(names[0], false, &windows, shell);
        let after_opening_click = minimized(&children);
        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }
        eprintln!("{after_minimizing_click:?} then {after_opening_click:?}");
        assert_eq!(windows.len(), 3, "all three showed");
        assert!(after_minimizing_click.is_empty(), "{after_minimizing_click:?}");
        assert_eq!(after_opening_click, [names[1]], "not the front one, nor the pinned one");
        for w in &windows {
            let quiet = LEAVING.lock().is_ok_and(|l| l.0.iter().any(|(raw, _)| *raw == w.id.0 as isize));
            assert_eq!(quiet, w.title == names[1], "{}: no genie only for the one put away", w.title);
        }
    }
}
