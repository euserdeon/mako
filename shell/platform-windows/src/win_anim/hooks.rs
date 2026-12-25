use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use shell_core::{ScreenRect, normalize_app_id};
use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EnumWindows,
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos, GetWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZE, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, PWSTR};

use super::capture::{extended_frame_bounds, is_window_cloaked};

const MIN_ANIM_WINDOW_DIM: i32 = 64;
const CLOSE_DEDUP_TTL: Duration = Duration::from_millis(500);
const CAPTURESTART_COOLDOWN: Duration = Duration::from_millis(300);

const IGNORED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "MakoDesktopWindow",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "MakoShellDockWindow",
    "MakoShellDockInput",
    "MakoWinAnimOverlay",
    "MakoWinAnimBackdropHost",
    "MakoGlassMenu",
];

#[derive(Debug, Clone, Copy)]
pub(crate) enum HookEvent {
    Foreground(isize),
    CaptureStart(isize),
    MoveSizeStart(isize),
    MoveSizeEnd(isize),
    MinimizeStart(isize),
    MinimizeEnd(isize),
    Destroy(isize),
    Show(isize),
    Hide(isize),
    Cloaked(isize),
    Uncloaked(isize),
    MaximizeChanged {
        hwnd: isize,
        maximized: bool,
        prev_bounds: Option<ScreenRect>,
        dragging: bool,
    },
}

thread_local! {
    static HOOK_QUEUE: RefCell<VecDeque<HookEvent>> = const { RefCell::new(VecDeque::new()) };
}

static FG_HWND: AtomicIsize = AtomicIsize::new(0);
static FG_STATE: Mutex<ForegroundState> = Mutex::new(ForegroundState::empty());

#[derive(Debug, Clone, Copy)]
struct ForegroundState {
    hwnd: isize,
    maximized: bool,
    dragging: bool,
    last_bounds: Option<ScreenRect>,
}

impl ForegroundState {
    const fn empty() -> Self {
        Self {
            hwnd: 0,
            maximized: false,
            dragging: false,
            last_bounds: None,
        }
    }

    fn track(&mut self, hwnd: isize, maximized: bool, bounds: Option<ScreenRect>) {
        self.hwnd = hwnd;
        self.maximized = maximized;
        self.dragging = false;
        self.last_bounds = bounds.filter(|r| !r.is_empty());
    }

    fn clear(&mut self) {
        *self = Self::empty();
    }

    /// Tracks `EVENT_SYSTEM_MOVESIZESTART` / `EVENT_SYSTEM_MOVESIZEEND` on the foreground window.
    fn observe_drag(&mut self, hwnd: isize, started: bool, bounds: Option<ScreenRect>) -> Option<HookEvent> {
        if hwnd == 0 || hwnd != self.hwnd {
            return None;
        }
        self.dragging = started;
        if let Some(rc) = bounds.filter(|r| !r.is_empty()) {
            self.last_bounds = Some(rc);
        }
        started.then_some(HookEvent::MoveSizeStart(hwnd))
    }

    /// Records the foreground window's latest bounds across moves/drags and emits
    /// `MaximizeChanged` with the last pre-transition bounds when `WS_MAXIMIZE` flips.
    fn observe_move(
        &mut self,
        hwnd: isize,
        maximized: bool,
        bounds: Option<ScreenRect>,
    ) -> Option<HookEvent> {
        if hwnd == 0 || hwnd != self.hwnd {
            return None;
        }
        let valid_bounds = bounds.filter(|r| !r.is_empty());
        if maximized != self.maximized {
            let prev_bounds = self.last_bounds;
            let dragging = self.dragging;
            self.maximized = maximized;
            if let Some(rc) = valid_bounds {
                self.last_bounds = Some(rc);
            }
            Some(HookEvent::MaximizeChanged {
                hwnd,
                maximized,
                prev_bounds,
                dragging,
            })
        } else {
            if let Some(rc) = valid_bounds {
                self.last_bounds = Some(rc);
            }
            None
        }
    }
}

pub(crate) fn push_hook_event(ev: HookEvent) {
    HOOK_QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        if q.len() < 256 {
            q.push_back(ev);
        }
    });
}

pub(crate) fn drain_hook_events(out: &mut Vec<HookEvent>) {
    HOOK_QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        while let Some(ev) = q.pop_front() {
            out.push(ev);
        }
    });
}

unsafe extern "system" fn sparse_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid() {
        return;
    }
    let raw = hwnd.0 as isize;
    let ev = match event {
        EVENT_SYSTEM_FOREGROUND => HookEvent::Foreground(raw),
        EVENT_SYSTEM_CAPTURESTART => HookEvent::CaptureStart(raw),
        EVENT_SYSTEM_MOVESIZEEND => HookEvent::MoveSizeEnd(raw),
        EVENT_SYSTEM_MINIMIZESTART => HookEvent::MinimizeStart(raw),
        EVENT_SYSTEM_MINIMIZEEND => HookEvent::MinimizeEnd(raw),
        EVENT_OBJECT_DESTROY => HookEvent::Destroy(raw),
        EVENT_OBJECT_SHOW => HookEvent::Show(raw),
        EVENT_OBJECT_HIDE => HookEvent::Hide(raw),
        EVENT_OBJECT_CLOAKED => HookEvent::Cloaked(raw),
        EVENT_OBJECT_UNCLOAKED => HookEvent::Uncloaked(raw),
        _ => return,
    };
    push_hook_event(ev);
}

/// Tracks drag start/end on the foreground window (`WindowMove::DragStarted`/`DragEnded`).
/// Called on the thread of `WindowMoves`.
pub(crate) fn foreground_drag_change(hwnd: HWND, started: bool) -> Option<HookEvent> {
    let raw = hwnd.0 as isize;
    if raw == 0 || raw != FG_HWND.load(Ordering::Acquire) {
        return None;
    }
    let bounds = extended_frame_bounds(hwnd);
    FG_STATE
        .lock()
        .ok()
        .and_then(|mut state| state.observe_drag(raw, started, bounds))
}

/// Whether the window that just moved is the foreground one, newly maximized or restored: then
/// which of the two, along with its last observed bounds before the flip. Called on the thread of
/// `WindowMoves`.
pub(crate) fn foreground_maximize_change(hwnd: HWND) -> Option<HookEvent> {
    let raw = hwnd.0 as isize;
    if raw == 0 || raw != FG_HWND.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: Read-only window style query on the live foreground HWND.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let maximized = (style & WS_MAXIMIZE.0) != 0;
    let bounds = extended_frame_bounds(hwnd);
    FG_STATE
        .lock()
        .ok()
        .and_then(|mut state| state.observe_move(raw, maximized, bounds))
}

/// Manages sparse global hooks, and which window is the foreground one for
/// `foreground_maximize_change` (B3 + NB3).
pub(crate) struct AnimWinEventHooks {
    sparse_hooks: Vec<HWINEVENTHOOK>,
}

impl AnimWinEventHooks {
    pub(crate) fn install() -> Self {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_CAPTURESTART),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_DESTROY),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let mut sparse_hooks = Vec::with_capacity(ranges.len());
        for (min_ev, max_ev) in ranges {
            // SAFETY: Out-of-context hook skipping our own PID (`NB3`); pumped by `MsgWaitForMultipleObjectsEx`.
            let h = unsafe {
                SetWinEventHook(min_ev, max_ev, None, Some(sparse_win_event_proc), 0, 0, flags)
            };
            if !h.is_invalid() {
                sparse_hooks.push(h);
            }
        }
        Self { sparse_hooks }
    }

    /// Follows the maximized state of the current eligible foreground window.
    pub(crate) fn track_foreground(&mut self, hwnd: HWND) {
        if hwnd.is_invalid() {
            self.clear_foreground();
            return;
        }
        let mut pid = 0u32;
        // SAFETY: Read-only thread/process query on a live HWND.
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || tid == 0 || pid == std::process::id() {
            self.clear_foreground();
            return;
        }
        // SAFETY: Read-only maximized style query.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let is_max = (style & WS_MAXIMIZE.0) != 0;
        let bounds = extended_frame_bounds(hwnd);
        let raw = hwnd.0 as isize;
        if let Ok(mut state) = FG_STATE.lock() {
            state.track(raw, is_max, bounds);
        }
        FG_HWND.store(raw, Ordering::Release);
    }

    pub(crate) fn clear_foreground(&mut self) {
        FG_HWND.store(0, Ordering::Release);
        if let Ok(mut state) = FG_STATE.lock() {
            state.clear();
        }
    }
}

impl Drop for AnimWinEventHooks {
    fn drop(&mut self) {
        self.clear_foreground();
        for h in self.sparse_hooks.drain(..) {
            // SAFETY: Unhooks sparse WinEvent hooks on the owning thread.
            let _ = unsafe { UnhookWinEvent(h) };
        }
        HOOK_QUEUE.with(|q| q.borrow_mut().clear());
    }
}

#[derive(Debug, Clone)]
pub(crate) struct WindowMeta {
    pub(crate) app_id: String,
    pub(crate) extended_bounds: ScreenRect,
    pub(crate) is_minimized: bool,
    pub(crate) is_maximized: bool,
    pub(crate) last_cloaked_at: Option<Instant>,
    /// Another app's window was over a part of it when last looked ([`KnownWindowRegistry::look_at_order`]).
    pub(crate) covered: bool,
}

/// Live metadata cache of eligible top-level windows (B7).
/// Prevents Win32 syscalls on dead HWNDs during `EVENT_OBJECT_DESTROY` and supports
/// zero-delay provisional `ScaleClose` on `EVENT_OBJECT_HIDE`.
pub(crate) struct KnownWindowRegistry {
    shell_pid: u32,
    windows: HashMap<isize, WindowMeta>,
    recently_closed: HashMap<isize, Instant>,
    last_capture_prewarm: Option<Instant>,
}

/// Whether a window at `over`, stacked above one at `rect`, hides a noticeable part of it.
pub(super) fn covers(over: ScreenRect, rect: ScreenRect) -> bool {
    let area = i64::from(rect.width) * i64::from(rect.height);
    super::overlap_area(over, rect) >= (area / 50).max(48 * 48)
}

/// Every top-level window, front to back.
fn top_level_windows() -> Vec<isize> {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to the `Vec<isize>` on the stack of the call below.
        let out = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
        out.push(hwnd.0 as isize);
        BOOL(1)
    }
    let mut hwnds: Vec<isize> = Vec::with_capacity(256);
    // SAFETY: Standard top-level window enumeration.
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM((&raw mut hwnds) as isize)) };
    hwnds
}

impl KnownWindowRegistry {
    pub(crate) fn new(shell_pid: u32) -> Self {
        let mut reg = Self {
            shell_pid,
            windows: HashMap::new(),
            recently_closed: HashMap::new(),
            last_capture_prewarm: None,
        };
        reg.seed_from_enum_windows();
        reg.look_at_order();
        reg
    }

    /// Notes which windows have another app's over them. Where a window was cannot be asked
    /// once it is gone, and one that closes behind others must not be drawn over them.
    pub(crate) fn look_at_order(&mut self) {
        let mut above: Vec<ScreenRect> = Vec::with_capacity(8);
        for raw in top_level_windows() {
            let Some(meta) = self.windows.get_mut(&raw) else {
                continue;
            };
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Read-only window state queries.
            let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
            // One on its way out keeps what was seen of it while it was there.
            if !shown || is_window_cloaked(hwnd) {
                continue;
            }
            let Some(rect) = extended_frame_bounds(hwnd) else {
                continue;
            };
            meta.covered = above.iter().any(|over| covers(*over, rect));
            // SAFETY: Read-only style query.
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            if ex_style & WS_EX_TOPMOST.0 == 0 {
                above.push(rect);
            }
        }
    }

    fn seed_from_enum_windows(&mut self) {
        for raw in top_level_windows() {
            let hwnd = HWND(raw as *mut c_void);
            self.refresh_if_eligible(hwnd);
        }
    }

    pub(crate) fn get(&self, hwnd: isize) -> Option<&WindowMeta> {
        self.windows.get(&hwnd)
    }

    pub(crate) fn get_mut(&mut self, hwnd: isize) -> Option<&mut WindowMeta> {
        self.windows.get_mut(&hwnd)
    }

    pub(crate) fn contains(&self, hwnd: isize) -> bool {
        self.windows.contains_key(&hwnd)
    }

    pub(crate) fn mark_cloaked(&mut self, hwnd: isize) {
        if let Some(meta) = self.windows.get_mut(&hwnd) {
            meta.last_cloaked_at = Some(Instant::now());
        }
    }

    pub(crate) fn mark_minimized(&mut self, hwnd: isize, minimized: bool) {
        if let Some(meta) = self.windows.get_mut(&hwnd) {
            meta.is_minimized = minimized;
        }
    }

    /// Queries a live window and inserts/updates it if eligible for Mako animations.
    pub(crate) fn refresh_if_eligible(&mut self, hwnd: HWND) -> Option<&WindowMeta> {
        let raw = hwnd.0 as isize;
        if !is_eligible_anim_window(hwnd, self.shell_pid) {
            return None;
        }
        // SAFETY: Read-only state queries on a verified live window.
        let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();
        let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
        let bounds = if is_minimized {
            self.windows
                .get(&raw)
                .map(|m| m.extended_bounds)
                .unwrap_or_default()
        } else {
            extended_frame_bounds(hwnd)?
        };
        if !is_minimized && (bounds.width < MIN_ANIM_WINDOW_DIM || bounds.height < MIN_ANIM_WINDOW_DIM)
        {
            return None;
        }
        let app_id = self
            .windows
            .get(&raw)
            .map(|m| m.app_id.clone())
            .unwrap_or_else(|| resolve_window_app_id(hwnd));

        let entry = self.windows.entry(raw).or_insert(WindowMeta {
            app_id,
            extended_bounds: bounds,
            is_minimized,
            is_maximized,
            last_cloaked_at: None,
            covered: false,
        });
        if !bounds.is_empty() && !is_minimized {
            entry.extended_bounds = bounds;
        }
        entry.is_minimized = is_minimized;
        entry.is_maximized = is_maximized;
        Some(entry)
    }

    /// Handles `EVENT_OBJECT_DESTROY` with **ZERO Win32 syscalls on the dead HWND** (B7).
    pub(crate) fn take_for_destroy(&mut self, hwnd: isize) -> Option<WindowMeta> {
        let meta = self.windows.remove(&hwnd)?;
        if meta.is_minimized || self.was_recently_closed(hwnd) {
            return None;
        }
        self.record_closed(hwnd);
        Some(meta)
    }

    /// Synchronous 0 ms eligibility check for a provisional `ScaleClose` triggered by `EVENT_OBJECT_HIDE`.
    /// Does NOT remove `WindowMeta` yet so Virtual Desktop `Cloaked` or late `MinimizeStart` can
    /// cancel/convert cleanly without losing metadata or cached textures.
    pub(crate) fn check_hide_for_provisional_close(&mut self, raw: isize, now: Instant) -> Option<WindowMeta> {
        self.prune_closed(now);
        if self.was_recently_closed(raw) {
            return None;
        }
        let meta = self.windows.get(&raw)?.clone();
        if meta.is_minimized {
            return None;
        }
        if let Some(cloaked_at) = meta.last_cloaked_at
            && now.duration_since(cloaked_at) < Duration::from_millis(200)
        {
            return None;
        }
        let hwnd = HWND(raw as *mut c_void);
        // SAFETY: Read-only liveness/visibility/cloaked checks on the hiding HWND.
        if unsafe { IsWindow(Some(hwnd)) }.as_bool()
            && (unsafe { IsWindowVisible(hwnd) }.as_bool()
                || unsafe { IsIconic(hwnd) }.as_bool()
                || is_window_cloaked(hwnd))
        {
            return None;
        }
        Some(meta)
    }

    /// Finalizes closure when a provisional `ScaleClose` completes (without having seen `Destroy`).
    pub(crate) fn finalize_closed(&mut self, hwnd: isize, now: Instant) {
        self.prune_closed(now);
        let _ = self.windows.remove(&hwnd);
        self.record_closed(hwnd);
    }

    /// NB2: O(1) geometric titlebar filter + 300 ms cooldown for `EVENT_SYSTEM_CAPTURESTART`.
    /// Body clicks (scrolling, text selection, buttons) return `false` in ~0 ns.
    pub(crate) fn should_prewarm_on_capture_start(&mut self, hwnd: HWND) -> bool {
        let raw = hwnd.0 as isize;
        if raw == 0 || raw != FG_HWND.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_capture_prewarm
            && now.duration_since(prev) < CAPTURESTART_COOLDOWN
        {
            return false;
        }
        let Some(ext) = extended_frame_bounds(hwnd) else {
            return false;
        };
        let mut pt = POINT::default();
        // SAFETY: Read-only cursor screen coordinate query.
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return false;
        }
        // SAFETY: Read-only per-window DPI query.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let titlebar_h = (56.0 * dpi).round() as i32;
        let in_titlebar =
            pt.x >= ext.x && pt.x <= ext.right() && pt.y >= ext.y && pt.y <= ext.y + titlebar_h;
        if in_titlebar {
            self.last_capture_prewarm = Some(now);
        }
        in_titlebar
    }

    fn was_recently_closed(&self, hwnd: isize) -> bool {
        self.recently_closed
            .get(&hwnd)
            .is_some_and(|at| at.elapsed() < CLOSE_DEDUP_TTL)
    }

    fn record_closed(&mut self, hwnd: isize) {
        self.recently_closed.insert(hwnd, Instant::now());
    }

    fn prune_closed(&mut self, now: Instant) {
        self.recently_closed
            .retain(|_, at| now.duration_since(*at) < CLOSE_DEDUP_TTL);
    }
}

/// Eligibility check matching Mako Dock rules while ALSO allowing UWP `ApplicationFrameWindow`
/// apps (Calculator, Windows Settings, Photos) to receive Genie & Scale transitions.
pub(crate) fn is_eligible_anim_window(hwnd: HWND, shell_pid: u32) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: Standard read-only window property queries.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == shell_pid {
            return false;
        }
        if is_window_cloaked(hwnd) {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let is_app = (ex & WS_EX_APPWINDOW.0) != 0;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 && !is_app {
            return false;
        }
        if (ex & WS_EX_NOACTIVATE.0) != 0 && !is_app {
            return false;
        }
        let has_owner = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if has_owner && !is_app {
            return false;
        }
        let is_bare_popup = (style & WS_POPUP.0) != 0
            && (style & (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0))
                == 0;
        if is_bare_popup && !is_app {
            return false;
        }

        let mut cls_buf = [0u16; 96];
        let len = GetClassNameW(hwnd, &mut cls_buf).max(0) as usize;
        let class_name = String::from_utf16_lossy(&cls_buf[..len]);
        if IGNORED_CLASSES
            .iter()
            .any(|ignored| class_name.eq_ignore_ascii_case(ignored))
        {
            return false;
        }
        if GetWindowTextLengthW(hwnd) == 0 && !class_name.eq_ignore_ascii_case("ApplicationFrameWindow")
        {
            return false;
        }
        true
    }
}

pub(crate) fn resolve_window_app_id(hwnd: HWND) -> String {
    if let Some(key) = crate::site_apps::key_of(hwnd) {
        return key;
    }
    let mut pid = 0u32;
    // SAFETY: Read-only window PID, executable path, and title lookup.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut title_buf = [0u16; 128];
        let title_len = GetWindowTextW(hwnd, &mut title_buf).max(0) as usize;
        let title = String::from_utf16_lossy(&title_buf[..title_len]);

        let mut exe_path = String::new();
        if let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut path_buf = [0u16; 512];
            let mut size = path_buf.len() as u32;
            if QueryFullProcessImageNameW(
                proc_h,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok()
            {
                exe_path = String::from_utf16_lossy(&path_buf[..size as usize]);
            }
            let _ = windows::Win32::Foundation::CloseHandle(proc_h);
        }

        let mut app_id = normalize_app_id(&exe_path, &title);
        if app_id.eq_ignore_ascii_case("applicationframehost") && !title.trim().is_empty() {
            app_id = title.trim().to_ascii_lowercase();
        }
        app_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "live: times what is asked of the windows open now, and changes nothing"]
    fn what_a_new_front_window_costs_live() {
        let mut registry = KnownWindowRegistry::new(0);
        let ms = |at: Instant| at.elapsed().as_secs_f64() * 1e3;
        // SAFETY: Read-only foreground lookup.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        eprintln!("{} windows, {} known", top_level_windows().len(), registry.windows.len());
        for _ in 0..4 {
            let at = Instant::now();
            registry.look_at_order();
            let order = ms(at);
            let at = Instant::now();
            registry.refresh_if_eligible(front);
            let refresh = ms(at);
            let at = Instant::now();
            let bounds = extended_frame_bounds(front);
            eprintln!("order {order:.2} refresh {refresh:.2} bounds {:.2} ms {bounds:?}", ms(at));
        }
    }

    #[test]
    fn a_window_is_covered_by_one_over_a_noticeable_part_of_it_alone() {
        let window = ScreenRect::new(100, 100, 1000, 500);
        assert!(covers(ScreenRect::new(0, 0, 1920, 1080), window), "a maximized one");
        assert!(covers(ScreenRect::new(900, 100, 600, 500), window), "a fifth of it");
        assert!(!covers(ScreenRect::new(1100, 100, 600, 500), window), "side by side");
        assert!(!covers(ScreenRect::new(-1920, 0, 1920, 1080), window), "on the other display");
        assert!(!covers(ScreenRect::new(1090, 100, 600, 500), window), "only its border");
    }

    #[test]
    fn destroy_uses_registry_without_calling_win32_on_dead_hwnd_and_deduplicates() {
        let mut reg = KnownWindowRegistry {
            shell_pid: std::process::id(),
            windows: HashMap::new(),
            recently_closed: HashMap::new(),
            last_capture_prewarm: None,
        };
        let fake_dead_hwnd: isize = 0x7FFF_DEAD;
        reg.windows.insert(
            fake_dead_hwnd,
            WindowMeta {
                app_id: "notepad".into(),
                extended_bounds: ScreenRect::new(100, 100, 800, 600),
                is_minimized: false,
                is_maximized: false,
                last_cloaked_at: None,
                covered: false,
            },
        );
        let first = reg.take_for_destroy(fake_dead_hwnd);
        assert!(first.is_some());
        assert_eq!(first.unwrap().app_id, "notepad");
        // Second duplicate event for the same HWND is suppressed.
        assert!(reg.take_for_destroy(fake_dead_hwnd).is_none());
    }

    #[test]
    fn foreground_state_tracks_dragged_bounds_and_emits_them_on_maximize() {
        let mut fg = ForegroundState::empty();
        let start = ScreenRect::new(100, 200, 900, 700);
        let dragged = ScreenRect::new(520, 12, 900, 700);
        let maximized = ScreenRect::new(0, 0, 1920, 1040);
        let restored = ScreenRect::new(400, 150, 900, 700);

        fg.track(0x10, false, Some(start));
        // Unrelated window moves are ignored.
        assert!(fg.observe_move(0x20, true, Some(maximized)).is_none());
        // Dragging the foreground window updates its pre-transition bounds without firing.
        assert!(fg.observe_move(0x10, false, Some(dragged)).is_none());
        // Dropping at top edge flips WS_MAXIMIZE -> emits the dragged drop bounds, not `start`.
        match fg.observe_move(0x10, true, Some(maximized)) {
            Some(HookEvent::MaximizeChanged {
                hwnd: 0x10,
                maximized: true,
                prev_bounds,
                dragging: false,
            }) => assert_eq!(prev_bounds, Some(dragged)),
            other => panic!("unexpected event: {other:?}"),
        }
        // Dragging down from maximized sets `dragging: true` on `MaximizeChanged`.
        assert!(matches!(
            fg.observe_drag(0x10, true, Some(maximized)),
            Some(HookEvent::MoveSizeStart(0x10))
        ));
        match fg.observe_move(0x10, false, Some(restored)) {
            Some(HookEvent::MaximizeChanged {
                hwnd: 0x10,
                maximized: false,
                prev_bounds,
                dragging: true,
            }) => assert_eq!(prev_bounds, Some(maximized)),
            other => panic!("unexpected event: {other:?}"),
        }
        // Ending drag clears `dragging` and emits no extra event.
        assert!(fg.observe_drag(0x10, false, Some(restored)).is_none());
        assert!(!fg.dragging);
    }
}
