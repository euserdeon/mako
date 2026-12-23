//! Mission Control, App Exposé and the hot corners, as macOS has them, on a thread of their own.
//!
//! - Mission Control: every window of each display goes, from where it is, to a grid with none
//!   over another, over the wallpaper blurred and darker; the Dock stays in front. A window is
//!   picked with the pointer or the keys and comes back to its place in front; Esc, its key or a
//!   click on the wallpaper sends them all back.
//! - App Exposé: the same with one app's windows, and its minimized ones in a row along the
//!   bottom. From the Dock's menu ("Show All Windows") and its own key.
//! - Hot corners (`input::CornerWatcher`): a corner of a display where the pointer rests opens one
//!   of them, the launcher, Notification Center, locks the screen, or puts the windows away.
//!
//! The windows are live (`DwmRegisterThumbnail`): DWM draws them where they are put each frame.
//! The glass of the Dock and the menus is drawn from a capture that hears no window of Mako's
//! (`dock_capture`): it is told when Mission Control comes and goes, and sees the blurred
//! wallpaper under it, not the clear layer with the pictures.
//! Closed, nothing runs: no window, no hook, no frame. The corners' hook runs only while a corner
//! does something. While it moves it draws at the display's own refresh, and stops once settled.

mod input;
mod overlay;
mod spaces;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{
    ArrowKey, DesktopPeek, ExposeArea, ExposeCandidate, ExposeMotion, ExposePhase, ExposeRect,
    ExposeScope, ExposeWindow, HotCornerAction, IconBitmap, MissionControlKeys,
    MissionControlPreferences, MonitorMetrics, PeekStep, ScreenRect, Spaces, StripHit, StripLayout,
    StripMotion, WindowId, WindowInfo, add_steps, choose_expose_windows, hit_expose, hit_strip,
    layout_expose, layout_minimized_row, layout_strip, remove_steps, should_show_in_dock,
    step_selection, steps_to, tab_selection,
};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    VK_DOWN, VK_ESCAPE, VK_F3, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_FOREGROUND,
    EnumWindows, GetCursorPos, GetForegroundWindow, IDC_ARROW, IsIconic, IsWindow,
    IsWindowVisible, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, ShowWindowAsync, TranslateMessage,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_DISPLAYCHANGE, WM_HOTKEY,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_QUIT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::alerts::AlertLook;
use crate::control::MISSION_CONTROL;
use crate::dock_capture::{GlassCaptures, LeftOut};
use crate::display_clock::{DisplayClock, display_period};
use crate::dpi::all_monitors_metrics;
use crate::glass_menu::HighResTimer;
use crate::window::DockWakeHandle;
use crate::window_query;

use self::input::{CornerWatcher, KeyHook, WM_MC_CORNER, WM_MC_KEY};
use self::overlay::{Backdrops, CARD_DIP, CAPTION_HEIGHT_DIP, Card, Decor, Overlay, StripPaint};

/// Whether it is open: not from when the windows begin to go back.
pub(crate) fn is_open() -> bool {
    MISSION_CONTROL.load(Ordering::Acquire)
}

/// It opens, or begins to close. It is placed right under the Docks, so what is above those would
/// stay over it: the island goes as it opens, and comes back with the windows.
fn tell_open(open: bool) {
    if MISSION_CONTROL.swap(open, Ordering::AcqRel) != open {
        crate::island::look_behind();
    }
}

/// What Mission Control asks of the Dock, which brings windows forward with its own motions and
/// runs the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissionAction {
    /// Bring this window forward: picked in Mission Control (out of the Dock when minimized), or
    /// the front one of those the Desktop corner brought back.
    Activate(WindowId),
    /// Open the launcher on the display at this place (a hot corner).
    Launcher(ScreenRect),
}

/// What the shell asks of Mission Control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissionRequest {
    /// Mission Control: opens, or closes when open.
    Toggle,
    /// Mission Control, open whatever was before.
    Open,
    /// Back to the windows, from Mission Control or App Exposé.
    Close,
    /// App Exposé of this app (lowercase key; `None`, the app in front): opens, or closes.
    AppWindows(Option<String>),
    /// The Desktop corner: puts the windows away, or brings them back.
    Desktop,
}

enum Command {
    Windows(Arc<Vec<WindowInfo>>),
    Look(Box<AlertLook>),
    Request(MissionRequest),
    /// For tests on a display of their own: only that display, and no keys taken.
    Confine(Option<ScreenRect>),
    Quit,
}

const WM_MC_COMMAND: u32 = WM_APP + 90;
/// A desktop's picture is made (`spaces::make_pictures`).
const WM_MC_PICTURE: u32 = WM_APP + 93;
/// Windows is done with the desktop keys pressed for Mission Control (`spaces::press`).
const WM_MC_KEYS_DONE: u32 = WM_APP + 94;
const HOTKEY_MISSION: i32 = 0x4D90;
const HOTKEY_APP: i32 = 0x4D91;
const SPI_SETDESKWALLPAPER: usize = 0x14;
const SPI_SETWORKAREA: usize = 0x2F;

/// The longest it goes without a frame while it moves, whatever paces it.
const FRAME_STALL: Duration = Duration::from_millis(50);

/// The running service; dropping it closes Mission Control and ends its thread.
pub struct MissionControlService {
    commands: Sender<Command>,
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl MissionControlService {
    /// `glass`: the captures behind the shell's glass, told when Mission Control comes and goes.
    pub fn start(
        look: AlertLook,
        shell_pid: u32,
        windows: Arc<Vec<WindowInfo>>,
        glass: GlassCaptures,
        action_tx: Sender<MissionAction>,
        dock_wake: DockWakeHandle,
    ) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-mission-control".into())
            .spawn(move || {
                // Which desktop a window is on is asked of COM.
                let _com = crate::tracker::ComStaGuard::init();
                let Some(service) = create_service_window() else {
                    let _ = ready_tx.send(0);
                    return;
                };
                let _ = ready_tx.send(service.0 as isize);
                let mut rt = Runtime::new(service, look, shell_pid, windows, glass, action_tx, dock_wake);
                rt.run(&inbox);
                tell_open(false);
                // SAFETY: This thread's own window.
                let _ = unsafe { DestroyWindow(service) };
            })
            .ok()?;
        let window = ready.recv().ok().filter(|&raw| raw != 0)?;
        Some(Self { commands, window, thread: Some(thread) })
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            // SAFETY: Wakes the service's own window, from any thread.
            let _ = unsafe {
                PostMessageW(Some(window_query::hwnd(self.window)), WM_MC_COMMAND, WPARAM(0), LPARAM(0))
            };
        }
    }

    /// The windows open now.
    pub fn update_windows(&self, windows: Arc<Vec<WindowInfo>>) {
        self.send(Command::Windows(windows));
    }

    /// Theme, accent and Settings → Desktop & Dock → Mission Control and Hot Corners, live.
    pub fn set_look(&self, look: AlertLook) {
        self.send(Command::Look(Box::new(look)));
    }

    pub fn request(&self, request: MissionRequest) {
        self.send(Command::Request(request));
    }

    /// For tests on a display of their own (`None` for every display): Mission Control opens on
    /// the display at `display` only, and neither takes the keys nor registers its own.
    #[doc(hidden)]
    pub fn confine(&self, display: Option<ScreenRect>) {
        self.send(Command::Confine(display));
    }

    /// The service window, for tests to post keys (`WM_APP + 91`) to.
    #[doc(hidden)]
    pub fn service_window(&self) -> isize {
        self.window
    }
}

impl Drop for MissionControlService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            crate::msg_wait::join_answering_messages(thread, Instant::now() + Duration::from_secs(2));
        }
    }
}

// ---- Messages to the thread's windows ----------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Pointer {
    Move(f32, f32),
    Down(f32, f32),
    Up(f32, f32),
    RightUp,
}

const WAKE_DISPLAY: u32 = 1;
const WAKE_WALLPAPER: u32 = 2;
const WAKE_FOREGROUND: u32 = 4;
const WAKE_PICTURES: u32 = 8;
const WAKE_SPACES: u32 = 16;
const WAKE_KEYS_DONE: u32 = 32;

thread_local! {
    static WAKE: Cell<u32> = const { Cell::new(0) };
    /// Keys, with Shift and Ctrl.
    static KEYS: RefCell<Vec<(u16, bool, bool)>> = const { RefCell::new(Vec::new()) };
    static HOTKEYS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    static CORNERS: RefCell<Vec<HotCornerAction>> = const { RefCell::new(Vec::new()) };
    /// Pointer events, by the display (its index in the session) of the window they came to.
    static POINTER: RefCell<Vec<(usize, Pointer)>> = const { RefCell::new(Vec::new()) };
}

fn wake(flag: u32) {
    WAKE.with(|w| w.set(w.get() | flag));
}

unsafe extern "system" fn service_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MC_COMMAND => return LRESULT(0),
        WM_MC_PICTURE => {
            wake(WAKE_PICTURES);
            return LRESULT(0);
        }
        WM_MC_KEYS_DONE => {
            wake(WAKE_KEYS_DONE);
            return LRESULT(0);
        }
        WM_MC_KEY => {
            KEYS.with(|q| q.borrow_mut().push((wparam.0 as u16, lparam.0 & 1 != 0, lparam.0 & 2 != 0)));
            return LRESULT(0);
        }
        WM_MC_CORNER => {
            if let Some(action) = HotCornerAction::ALL.get(wparam.0) {
                CORNERS.with(|q| q.borrow_mut().push(*action));
            }
            return LRESULT(0);
        }
        WM_HOTKEY => {
            HOTKEYS.with(|q| q.borrow_mut().push(wparam.0 as i32));
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            wake(WAKE_DISPLAY);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA => wake(WAKE_DISPLAY),
        WM_SETTINGCHANGE if wparam.0 == SPI_SETDESKWALLPAPER => wake(WAKE_WALLPAPER),
        _ => {}
    }
    // SAFETY: Default handling for the hidden service window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let at = || {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        (x, y)
    };
    let event = match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => Some(Pointer::Move(at().0, at().1)),
        WM_LBUTTONDOWN => Some(Pointer::Down(at().0, at().1)),
        WM_LBUTTONUP => Some(Pointer::Up(at().0, at().1)),
        WM_RBUTTONUP => Some(Pointer::RightUp),
        _ => None,
    };
    if let (Some(event), Some(display)) = (event, overlay::display_index(hwnd)) {
        POINTER.with(|q| q.borrow_mut().push((display, event)));
        return LRESULT(0);
    }
    // SAFETY: Default handling for Mission Control's own window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn foreground_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    wake(WAKE_FOREGROUND);
}

fn ensure_classes() {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        // SAFETY: Registers this module's two window classes, once.
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let classes: [(PCWSTR, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT); 2] = [
                (w!("MakoMissionControlService"), service_proc),
                (w!("MakoMissionControl"), overlay_proc),
            ];
            for (name, proc_fn) in classes {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(proc_fn),
                    hInstance: module.into(),
                    hCursor: cursor,
                    lpszClassName: name,
                    ..Default::default()
                };
                RegisterClassExW(&class);
            }
        }
    });
}

fn create_service_window() -> Option<HWND> {
    ensure_classes();
    // SAFETY: A hidden window of this thread, destroyed when the thread ends.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("MakoMissionControlService"),
            w!("Mako Mission Control Service"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()
    }
}

// ---- What is open --------------------------------------------------------------------------------

/// A window or a minimized window's card, by its display and its place there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Window(usize, usize),
    Card(usize, usize),
}

/// Mission Control on one display.
struct Shown {
    metrics: MonitorMetrics,
    overlay: Overlay,
    /// In the grid, by slot (the order their pictures were made in, back to front).
    windows: Vec<ExposeWindow>,
    gone: Vec<bool>,
    motion: ExposeMotion,
    area: ExposeArea,
    cards: Vec<(ExposeWindow, ExposeRect, Option<Arc<IconBitmap>>)>,
}

impl Shown {
    fn rect(&self, slot: usize) -> Option<ExposeRect> {
        if self.gone.get(slot).copied().unwrap_or(true) {
            return None;
        }
        self.motion.rect(slot)
    }

    /// Lays the windows still there out again, and sends each to its new place.
    fn relayout(&mut self, group_by_app: bool) {
        let kept: Vec<usize> = (0..self.windows.len()).filter(|&i| !self.gone[i]).collect();
        let windows: Vec<ExposeWindow> = kept.iter().map(|&i| self.windows[i].clone()).collect();
        let rects = layout_expose(&windows, self.area, group_by_app);
        for (slot, rect) in kept.into_iter().zip(rects) {
            self.motion.retarget(slot, rect);
        }
    }
}

struct Session {
    scope: ExposeScope,
    shown: Vec<Shown>,
    /// The window or card the ring is on (the pointer's, or the keys').
    focus: Option<Pick>,
    /// What the left button went down on.
    press: Option<Option<Pick>>,
    closing: bool,
    /// A minimized window picked: brought back once Mission Control is gone.
    after: Option<WindowId>,
    /// Windows' desktops along the top (Mission Control only).
    spaces: Option<SpacesState>,
    /// Another window came in front, or the desktops changed: when to look, once Windows settled,
    /// and whether a window came in front (an app, from the Dock, say, closes it; another
    /// desktop has it show that one's windows).
    settle: Option<(Instant, bool)>,
    _keys: Option<KeyHook>,
    foreground: Option<HWINEVENTHOOK>,
    /// The refresh of the display the pointer is on, which paces its frames.
    clock: Option<DisplayClock>,
    period: Duration,
    /// Whether the glass was told it is all there.
    told_open: bool,
    /// The clear layers, left out of the glass's captures (dropped last, once they are gone).
    _left_out: Vec<LeftOut>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(hook) = self.foreground.take() {
            // SAFETY: Balances `SetWinEventHook`.
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}

impl Session {
    fn moving(&self) -> bool {
        self.shown.iter().any(|shown| shown.motion.is_moving())
            || self.spaces.as_ref().is_some_and(|state| state.motion.is_moving())
    }

    fn is_open(&self) -> bool {
        !self.closing && self.shown.iter().all(|shown| shown.motion.is_open())
    }

    /// Every window and card, where it settles, for the keys.
    fn picks(&self) -> Vec<(Pick, ExposeRect)> {
        let mut picks = Vec::new();
        for (d, shown) in self.shown.iter().enumerate() {
            for slot in 0..shown.windows.len() {
                if !shown.gone[slot]
                    && let Some(rect) = shown.motion.grid_rect(slot)
                {
                    picks.push((Pick::Window(d, slot), rect));
                }
            }
            for (c, (_, rect, _)) in shown.cards.iter().enumerate() {
                picks.push((Pick::Card(d, c), *rect));
            }
        }
        picks
    }

    /// What is under the pointer at `point` (screen pixels) on display `d`.
    fn hit(&self, d: usize, point: (f32, f32)) -> Option<Pick> {
        let shown = self.shown.get(d)?;
        let rects: Vec<ExposeRect> = (0..shown.windows.len())
            .map(|slot| shown.rect(slot).unwrap_or_default())
            .collect();
        if let Some(slot) = hit_expose(&rects, shown.overlay.stack(), point) {
            return Some(Pick::Window(d, slot));
        }
        shown
            .cards
            .iter()
            .position(|(_, rect, _)| rect.contains(point))
            .map(|c| Pick::Card(d, c))
    }

    fn window_of(&self, pick: Pick) -> Option<&ExposeWindow> {
        match pick {
            Pick::Window(d, slot) => self.shown.get(d)?.windows.get(slot),
            Pick::Card(d, c) => self.shown.get(d)?.cards.get(c).map(|(window, ..)| window),
        }
    }
}

/// Windows' desktops along the top of Mission Control.
struct SpacesState {
    spaces: Spaces,
    names: Vec<String>,
    /// Each desktop's own wallpaper, when it has one (the one in front shows the display's).
    paths: Vec<Option<String>>,
    motion: StripMotion,
    hovered: Option<usize>,
    /// What the button went down on, on the strip.
    press: Option<StripHit>,
    /// Each desktop's windows on each display, from the back, with where they are as shares of
    /// it: `[desktop][display]`.
    windows: Vec<Vec<Vec<(isize, ExposeRect)>>>,
    watch: Option<spaces::SpacesWatch>,
    /// Until then a change of the window in front is Mission Control's own doing: desktops
    /// being added or taken away, or gone to with the keys.
    quiet_until: Option<Instant>,
    /// Windows' desktop keys are being pressed: nothing else is done with the desktops until
    /// Windows is through with them.
    busy: bool,
}

/// How long after Windows is through with its desktop keys a window coming in front is still
/// their doing.
const SPACES_QUIET: Duration = Duration::from_millis(500);
/// How long after the desktops change Mission Control looks at them: Explorer writes them down
/// in a few steps.
const SPACES_SETTLE: Duration = Duration::from_millis(200);
/// How long after another window came in front Mission Control looks whether a desktop changed.
const FOREGROUND_SETTLE: Duration = Duration::from_millis(150);

impl SpacesState {
    fn new(spaces: Spaces, open: bool, _look: &AlertLook) -> Self {
        let mut state = Self {
            spaces: Spaces::default(),
            names: Vec::new(),
            paths: Vec::new(),
            motion: StripMotion::at(open),
            hovered: None,
            press: None,
            windows: Vec::new(),
            watch: None,
            quiet_until: None,
            busy: false,
        };
        state.set_spaces(spaces);
        state
    }

    fn set_spaces(&mut self, spaces: Spaces) {
        let t = shell_core::ui_strings(shell_core::active_language());
        self.names = spaces
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| name.clone().unwrap_or_else(|| shell_core::i18n::fill(t.space_name, &[&(i + 1)])))
            .collect();
        self.paths = spaces.ids.iter().map(spaces::space_wallpaper).collect();
        if self.hovered.is_some_and(|i| i >= spaces.len()) {
            self.hovered = None;
        }
        self.windows.resize(spaces.len(), Vec::new());
        self.spaces = spaces;
    }

    fn layout(&self, metrics: MonitorMetrics, open: f32) -> StripLayout {
        layout_strip(self.spaces.len(), ExposeRect::from_screen(metrics.screen_rect), metrics.dpi_scale, open)
    }

    fn quiet(&mut self) {
        self.quiet_until = Some(Instant::now() + SPACES_QUIET);
    }

    fn is_quiet(&self) -> bool {
        self.quiet_until.is_some_and(|until| Instant::now() < until)
    }

    /// Which desktop each window of `infos` is on, and where on which of `displays`.
    fn find_windows(&mut self, infos: &[WindowInfo], shell_pid: u32, displays: &[MonitorMetrics]) {
        let desktop_of = spaces::DesktopOf::new();
        let rects: Vec<ScreenRect> = displays.iter().map(|m| m.screen_rect).collect();
        let mut out = vec![vec![Vec::new(); displays.len()]; self.spaces.len()];
        // From the back, so the front ones are drawn last.
        for info in infos.iter().rev() {
            let mut seen = info.clone();
            seen.is_cloaked = false;
            if info.is_minimized || !should_show_in_dock(&seen, shell_pid) {
                continue;
            }
            let hwnd = window_query::hwnd(info.id.0 as isize);
            let cloak = spaces::cloak_flags(hwnd);
            let current = self.spaces.current;
            // Its desktop. One Windows cannot place (a packaged app's frame that is not running,
            // as Settings left in the background) is no window of any. With one desktop Windows
            // lists none: every window is on it.
            let desktop = match desktop_of.of(hwnd) {
                Some(id) => match self.spaces.ids.iter().position(|known| *known == id) {
                    Some(desktop) => desktop,
                    None if self.spaces.len() == 1 => 0,
                    None => continue,
                },
                None => continue,
            };
            // In front, the windows the grid has: none hidden. Elsewhere Windows hides them all
            // (`DWM_CLOAKED_SHELL`), but not those their own app hid (`DWM_CLOAKED_APP`).
            let shown = if desktop == current { cloak == 0 } else { cloak & 1 == 0 };
            if !shown {
                continue;
            }
            let on = [desktop];
            let Some(frame) = window_query::frame_rect(hwnd) else {
                continue;
            };
            let Some(d) = shell_core::mission_control::display_of(frame, &rects) else {
                continue;
            };
            let r = rects[d];
            let share = ExposeRect::new(
                (frame.x - r.x) as f32 / r.width.max(1) as f32,
                (frame.y - r.y) as f32 / r.height.max(1) as f32,
                frame.width as f32 / r.width.max(1) as f32,
                frame.height as f32 / r.height.max(1) as f32,
            );
            for desktop in on {
                out[desktop][d].push((info.id.0 as isize, share));
            }
        }
        self.windows = out;
    }
}

// ---- The thread ----------------------------------------------------------------------------------

struct Runtime {
    service: HWND,
    shell_pid: u32,
    look: AlertLook,
    prefs: MissionControlPreferences,
    windows: Arc<Vec<WindowInfo>>,
    glass: GlassCaptures,
    action_tx: Sender<MissionAction>,
    dock_wake: DockWakeHandle,
    hotkeys: Option<MissionControlKeys>,
    corners: Option<CornerWatcher>,
    session: Option<Session>,
    peek: DesktopPeek,
    /// The wallpaper of each display, as it is and blurred, by where the display is, with the
    /// wallpaper it was made from: made once, not each time it opens.
    backdrops: HashMap<(i32, i32, i32, i32), (crate::wallpaper::WallpaperFingerprint, Backdrops)>,
    icons: HashMap<String, Option<Arc<IconBitmap>>>,
    confined: Option<ScreenRect>,
    timer: Option<HighResTimer>,
    timer_set: Option<HANDLE>,
    /// Opened since the last frame: its motion starts now, not when the last one was drawn.
    fresh: bool,
    /// The desktops' pictures (their wallpapers, small), by file, or by display for the one in
    /// front (`display:` and where it is).
    pictures: HashMap<String, Arc<spaces::Picture>>,
    pictures_pending: std::collections::HashSet<String>,
    picture_tx: Sender<spaces::Picture>,
    picture_rx: Receiver<spaces::Picture>,
}

impl Runtime {
    fn new(
        service: HWND,
        look: AlertLook,
        shell_pid: u32,
        windows: Arc<Vec<WindowInfo>>,
        glass: GlassCaptures,
        action_tx: Sender<MissionAction>,
        dock_wake: DockWakeHandle,
    ) -> Self {
        let prefs = look.appearance.mission_control;
        let (picture_tx, picture_rx) = mpsc::channel();
        let mut rt = Self {
            service,
            shell_pid,
            look,
            prefs,
            windows,
            glass,
            action_tx,
            dock_wake,
            hotkeys: None,
            corners: None,
            session: None,
            peek: DesktopPeek::default(),
            backdrops: HashMap::new(),
            icons: HashMap::new(),
            confined: None,
            timer: HighResTimer::new(),
            timer_set: None,
            fresh: false,
            pictures: HashMap::new(),
            pictures_pending: std::collections::HashSet::new(),
            picture_tx,
            picture_rx,
        };
        rt.sync_hotkeys();
        rt.sync_corners();
        rt
    }

    fn emit(&self, action: MissionAction) {
        if self.action_tx.send(action).is_ok() {
            self.dock_wake.wake();
        }
    }

    fn run(&mut self, inbox: &Receiver<Command>) {
        let mut last = Instant::now();
        let mut carry = 0.0;
        loop {
            let moving = self.session.as_ref().is_some_and(Session::moving);
            let due = self.wait(moving) || (moving && last.elapsed() >= FRAME_STALL);

            let mut msg = MSG::default();
            // SAFETY: This thread's own message loop.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                // SAFETY: Standard dispatch.
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Ok(command) = inbox.try_recv() {
                match command {
                    Command::Windows(windows) => self.windows_changed(windows),
                    Command::Look(look) => self.look_changed(*look),
                    Command::Request(request) => self.handle_request(request),
                    Command::Confine(display) => {
                        self.confined = display;
                        self.sync_hotkeys();
                    }
                    Command::Quit => {
                        self.session = None;
                        self.hotkeys_off();
                        self.corners = None;
                        return;
                    }
                }
            }
            for id in HOTKEYS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
                match id {
                    HOTKEY_MISSION => self.handle_request(MissionRequest::Toggle),
                    HOTKEY_APP => self.handle_request(MissionRequest::AppWindows(None)),
                    _ => {}
                }
            }
            for action in CORNERS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
                self.corner(action);
            }
            for (vk, shift, ctrl) in KEYS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
                self.key(vk, shift, ctrl);
            }
            for (display, event) in POINTER.with(|q| std::mem::take(&mut *q.borrow_mut())) {
                self.pointer(display, event);
            }
            let woken = WAKE.with(|w| w.replace(0));
            if woken & WAKE_WALLPAPER != 0 {
                self.backdrops.clear();
            }
            if woken & WAKE_DISPLAY != 0 {
                self.backdrops.clear();
                self.sync_corners();
                // Its places are another display's now: gone at once.
                self.session = None;
            }
            if woken & WAKE_PICTURES != 0 {
                for picture in self.picture_rx.try_iter() {
                    self.pictures_pending.remove(&picture.path);
                    self.pictures.insert(picture.path.clone(), Arc::new(picture));
                }
                self.redecorate();
            }
            if let Some(session) = &mut self.session
                && !session.closing
            {
                let busy = session.spaces.as_ref().is_some_and(|state| state.busy || state.is_quiet());
                let came = session.settle.is_some_and(|(_, came)| came);
                if woken & WAKE_SPACES != 0 {
                    if let Some(watch) = session.spaces.as_ref().and_then(|state| state.watch.as_ref()) {
                        watch.arm();
                    }
                    if !session.spaces.as_ref().is_some_and(|state| state.busy) {
                        session.settle = Some((Instant::now() + SPACES_SETTLE, came));
                    }
                }
                if woken & WAKE_FOREGROUND != 0 && !busy {
                    // Another app came forward (from the Dock, say), or another desktop (its
                    // keys): which, once Windows settled.
                    session.settle = Some((Instant::now() + FOREGROUND_SETTLE, true));
                }
                if woken & WAKE_KEYS_DONE != 0
                    && let Some(state) = &mut session.spaces
                {
                    state.busy = false;
                    state.quiet();
                    session.settle = Some((Instant::now(), false));
                }
            }
            if let Some((at, came)) = self.session.as_ref().and_then(|session| session.settle)
                && Instant::now() >= at
            {
                self.settled(came);
            }

            let open = self.session.as_ref().is_some_and(|session| !session.closing);
            tell_open(open);

            if std::mem::take(&mut self.fresh) {
                // Making the windows is not part of the motion, which starts now.
                (last, carry) = (Instant::now(), 0.0);
                continue;
            }
            let moving = self.session.as_ref().is_some_and(Session::moving);
            if moving && !due {
                continue;
            }
            let now = Instant::now();
            let dt = if moving {
                let period = self.session.as_ref().map_or(0.008, |s| s.period.as_secs_f32()).max(0.001);
                refresh_dt(now.duration_since(last).as_secs_f32(), period, &mut carry)
            } else {
                carry = 0.0;
                0.0
            };
            last = now;
            self.tick(dt);
        }
    }

    /// Waits for a message, or, while it moves, for the next frame. Whether a frame is due.
    fn wait(&mut self, moving: bool) -> bool {
        let session = self.session.as_ref();
        let frame = if !moving {
            None
        } else if let Some(clock) = session.and_then(|s| s.clock.as_ref()) {
            clock.arm();
            Some(clock.handle())
        } else {
            if self.timer_set.is_none() {
                let period = session.map_or(Duration::from_millis(8), |s| s.period);
                self.timer_set = self.timer.as_ref().and_then(|timer| timer.arm(period));
            }
            self.timer_set
        };
        // The desktops changing, while open.
        let watch = session
            .and_then(|s| s.spaces.as_ref())
            .and_then(|state| state.watch.as_ref())
            .map(spaces::SpacesWatch::handle);
        let handles: Vec<HANDLE> = frame.into_iter().chain(watch).collect();
        let mut timeout = match (moving, frame.is_none()) {
            (false, _) => INFINITE,
            (true, true) => 8,
            (true, false) => FRAME_STALL.as_millis() as u32,
        };
        if let Some((at, _)) = session.and_then(|s| s.settle) {
            let left = at.saturating_duration_since(Instant::now()).as_millis() as u32;
            timeout = timeout.min(left.max(1));
        }
        // SAFETY: Parks at no cost while nothing moves; wakes at once for input.
        let woke = unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        let watch_index = u32::from(frame.is_some());
        if watch.is_some() && woke.0 == WAIT_OBJECT_0.0 + watch_index {
            wake(WAKE_SPACES);
        }
        let due = !moving
            || (frame.is_some() && woke == WAIT_OBJECT_0)
            || woke == WAIT_TIMEOUT
            // SAFETY: A live handle, looked at without waiting.
            || frame.is_some_and(|frame| unsafe { WaitForSingleObject(frame, 0) } == WAIT_OBJECT_0);
        if due {
            self.timer_set = None;
        }
        due
    }

    // ---- Settings --------------------------------------------------------------------------

    fn look_changed(&mut self, look: AlertLook) {
        let before = self.prefs;
        self.prefs = look.appearance.mission_control;
        self.look = look;
        if before.keys != self.prefs.keys {
            self.sync_hotkeys();
        }
        if before.hot_corners != self.prefs.hot_corners {
            self.sync_corners();
        }
        if before.group_by_app != self.prefs.group_by_app
            && let Some(session) = &mut self.session
            && !session.closing
            && !session.scope.is_app()
        {
            for shown in &mut session.shown {
                shown.relayout(self.prefs.group_by_app);
            }
        }
        self.redecorate();
    }

    fn hotkeys_off(&mut self) {
        if self.hotkeys.take().is_some() {
            // SAFETY: Unregisters this window's own hotkeys (a missing one is ignored).
            unsafe {
                let _ = UnregisterHotKey(Some(self.service), HOTKEY_MISSION);
                let _ = UnregisterHotKey(Some(self.service), HOTKEY_APP);
            }
        }
    }

    fn sync_hotkeys(&mut self) {
        self.hotkeys_off();
        let keys = self.prefs.keys;
        if self.confined.is_some() {
            return;
        }
        let Some(bindings) = hotkey_bindings(keys) else {
            return;
        };
        for (id, (mods, vk)) in [HOTKEY_MISSION, HOTKEY_APP].into_iter().zip(bindings) {
            // SAFETY: This thread's own window; a key another app holds is left to it.
            if unsafe { RegisterHotKey(Some(self.service), id, mods | MOD_NOREPEAT, vk) }.is_err() {
                crate::shell_diag(&format!("mission control: key {id:#x} is taken"));
            }
        }
        self.hotkeys = Some(keys);
    }

    fn sync_corners(&mut self) {
        let corners = self.prefs.hot_corners;
        if !corners.any() {
            self.corners = None;
            return;
        }
        let displays: Vec<ScreenRect> = all_monitors_metrics().iter().map(|m| m.metrics.screen_rect).collect();
        match &self.corners {
            Some(watcher) => watcher.update(corners, displays),
            None => self.corners = CornerWatcher::start(self.service, corners, displays),
        }
    }

    // ---- Requests ------------------------------------------------------------------------------

    fn handle_request(&mut self, request: MissionRequest) {
        if self.session.as_ref().is_some_and(|session| session.closing) {
            // Going back already: a few frames more and it is gone.
            return;
        }
        let open = self.session.as_ref().map(|session| &session.scope);
        match (&request, open) {
            (MissionRequest::Open, Some(ExposeScope::All)) => return,
            (MissionRequest::Close, _) => return self.close(None),
            _ => {}
        }
        if let Some(session) = &self.session {
            // Its key, the Dock's menu or a corner again: back to the windows. The other key
            // goes from one to the other, as on the Mac.
            let other = matches!(
                (&request, &session.scope),
                (MissionRequest::Toggle | MissionRequest::Open, ExposeScope::App(_))
                    | (MissionRequest::AppWindows(_), ExposeScope::All)
            );
            self.close(None);
            if !other {
                return;
            }
            self.session = None;
        }
        match request {
            MissionRequest::Toggle | MissionRequest::Open => self.open(ExposeScope::All),
            MissionRequest::Close => {}
            MissionRequest::AppWindows(app) => {
                if let Some(app) = app.or_else(|| self.front_app()) {
                    self.open(ExposeScope::App(app.to_ascii_lowercase()));
                }
            }
            MissionRequest::Desktop => {
                self.session = None;
                self.desktop();
            }
        }
    }

    fn corner(&mut self, action: HotCornerAction) {
        if full_screen_under_pointer() {
            // A game or a film on this display: a pointer in its corner is part of it.
            return;
        }
        match action {
            HotCornerAction::Nothing => {}
            HotCornerAction::MissionControl => self.handle_request(MissionRequest::Toggle),
            HotCornerAction::AppWindows => self.handle_request(MissionRequest::AppWindows(None)),
            HotCornerAction::Desktop => self.handle_request(MissionRequest::Desktop),
            HotCornerAction::NotificationCenter => crate::system_status::trigger_windows_notification_center(),
            HotCornerAction::Launcher => {
                let display = pointer_display().map_or_else(ScreenRect::default, |m| m.screen_rect);
                self.emit(MissionAction::Launcher(display));
            }
            HotCornerAction::LockScreen => {
                // SAFETY: Locks the workstation, as Win+L does.
                let _ = unsafe { LockWorkStation() };
            }
        }
    }

    /// The app of the window in front, or of the one the tracker last saw focused.
    fn front_app(&self) -> Option<String> {
        // SAFETY: Plain read.
        let front = unsafe { GetForegroundWindow() }.0 as u64;
        self.windows
            .iter()
            .filter(|info| should_show_in_dock(info, self.shell_pid))
            .find(|info| info.id.0 == front)
            .or_else(|| {
                self.windows
                    .iter()
                    .find(|info| info.is_focused && should_show_in_dock(info, self.shell_pid))
            })
            .map(shell_core::mission_control::app_key)
    }

    // ---- Opening -------------------------------------------------------------------------------

    fn open(&mut self, scope: ExposeScope) {
        self.open_with(scope, false, false);
    }

    /// Opens on `scope`, its windows already in the grid with `snap` (another desktop came in
    /// front while it was open), the Spaces strip open with `strip_open`. What was open goes only
    /// once the new layers are over it, so nothing is missing for a frame.
    fn open_with(&mut self, scope: ExposeScope, snap: bool, strip_open: bool) {
        let mut old = self.session.take();
        let mut monitors: Vec<MonitorMetrics> = all_monitors_metrics().into_iter().map(|m| m.metrics).collect();
        if let Some(only) = self.confined {
            monitors.retain(|m| m.screen_rect == only);
        }
        if monitors.is_empty() {
            return;
        }
        let displays: Vec<ScreenRect> = monitors.iter().map(|m| m.screen_rect).collect();
        let pointer = pointer_at();
        let home = displays
            .iter()
            .position(|d| d.contains(pointer.0, pointer.1))
            .unwrap_or(0);

        let z = z_order();
        let infos: Vec<WindowInfo> = self
            .windows
            .iter()
            .filter(|info| {
                let hwnd = window_query::hwnd(info.id.0 as isize);
                // SAFETY: Plain reads; a window gone since the tracker looked is left out.
                unsafe { IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() }
            })
            .map(|info| {
                let mut info = info.clone();
                let hwnd = window_query::hwnd(info.id.0 as isize);
                // SAFETY: Plain read: whether it is minimized now.
                info.is_minimized = unsafe { IsIconic(hwnd) }.as_bool();
                // On another desktop now or not: the tracker may not have looked since.
                info.is_cloaked = window_query::is_cloaked(hwnd);
                info
            })
            .collect();
        let candidates: Vec<ExposeCandidate<'_>> = infos
            .iter()
            .map(|info| {
                let raw = info.id.0 as isize;
                ExposeCandidate {
                    info,
                    frame: (!info.is_minimized).then(|| window_query::frame_rect(window_query::hwnd(raw))).flatten(),
                    z: z.get(&raw).copied().unwrap_or(usize::MAX),
                }
            })
            .collect();
        let chosen = choose_expose_windows(&candidates, self.shell_pid, &displays, home, &scope);
        if scope.is_app() && chosen.iter().all(Vec::is_empty) {
            return;
        }
        // Windows' desktops along the top, in Mission Control only.
        let mut spaces = (!scope.is_app()).then(|| {
            let spaces = spaces::read_spaces();
            SpacesState::new(spaces, strip_open, &self.look)
        });

        // Before its windows are made, which takes a moment: the island goes along with the others.
        tell_open(true);
        let fronts = dock_windows();
        let reduce = self.look.appearance.reduce_motion;
        let mut shown_all = Vec::with_capacity(monitors.len());
        for (index, (metrics, windows)) in monitors.iter().zip(chosen).enumerate() {
            let (grid, minimized): (Vec<ExposeWindow>, Vec<ExposeWindow>) =
                windows.into_iter().partition(|w| !w.minimized);
            // Made from the back, so the front window is drawn over the others.
            let mut grid = grid;
            grid.sort_by_key(|w| std::cmp::Reverse(w.z));
            let strip = spaces.as_ref().map(|state| state.layout(*metrics, if strip_open { 1.0 } else { 0.0 }));
            let area = self.area(*metrics, !minimized.is_empty(), strip.as_ref().map(|s| s.bottom));
            let rects = layout_expose(&grid, area, self.prefs.group_by_app && !scope.is_app());
            let backdrops = self.backdrops(*metrics);
            let strip_height = spaces.as_ref().map(|state| {
                (state.layout(*metrics, 1.0).bottom - metrics.screen_rect.y as f32).ceil() as i32
            });
            let Some(mut overlay) = Overlay::create(*metrics, &backdrops, index, strip_height) else {
                continue;
            };
            for window in &grid {
                overlay.add_window(window.id.0 as isize, window.frame);
            }
            let ways: Vec<(ExposeRect, ExposeRect)> = grid
                .iter()
                .zip(&rects)
                .map(|(window, to)| (ExposeRect::from_screen(window.frame), *to))
                .collect();
            let mut motion = ExposeMotion::open(&ways);
            if snap || reduce {
                motion.snap_open();
            }
            for slot in 0..grid.len() {
                overlay.place(slot, motion.rect(slot));
            }
            let cards = self.cards(*metrics, area, minimized);
            overlay.show(&fronts);
            if snap {
                overlay.set_opacity(1.0);
            }
            shown_all.push(Shown {
                metrics: *metrics,
                gone: vec![false; grid.len()],
                windows: grid,
                motion,
                area,
                cards,
                overlay,
            });
        }
        if shown_all.is_empty() {
            return;
        }
        if let Some(state) = &mut spaces {
            let metrics: Vec<MonitorMetrics> = shown_all.iter().map(|shown| shown.metrics).collect();
            state.find_windows(&infos, self.shell_pid, &metrics);
            state.watch = spaces::SpacesWatch::start();
        }
        let home_rect = displays[home.min(displays.len() - 1)];
        // The glass sees the blurred wallpaper from now on, under the pictures.
        let tops: Vec<HWND> = shown_all.iter().map(|shown| shown.overlay.top_window()).collect();
        let mut left_out = Vec::new();
        for capture in self.glass.all() {
            left_out.extend(tops.iter().filter_map(|&top| capture.leave_out(top)));
            capture.request_visual_refresh();
        }
        // The hook of what was open goes on: two at once would share one target, and the old
        // one's going would leave the new one deaf.
        let keys = match old.as_mut().and_then(|old| old._keys.take()) {
            Some(keys) => Some(keys),
            None if self.confined.is_none() => KeyHook::install(self.service),
            None => None,
        };
        // SAFETY: An out-of-context hook called back on this thread, removed with the session.
        let foreground = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        self.session = Some(Session {
            scope,
            shown: shown_all,
            focus: None,
            press: None,
            closing: false,
            after: None,
            spaces,
            settle: None,
            _keys: keys,
            foreground: (!foreground.is_invalid()).then_some(foreground),
            clock: DisplayClock::of(home_rect),
            period: display_period(home_rect),
            told_open: false,
            _left_out: left_out,
        });
        self.request_pictures();
        self.redecorate();
        self.tick(0.0);
        // The motion starts once Windows shows the new layers: it takes a frame or more to.
        // SAFETY: Waits for DWM's next composition; no window of ours is in its way.
        let _ = unsafe { DwmFlush() };
        // Now under the new layers, what was open goes.
        drop(old);
        self.fresh = true;
    }

    /// Where the windows go on `display`: under the Spaces strip (`strip_bottom`, screen pixels),
    /// clear of the Dock, and over App Exposé's row of minimized windows when it has one.
    fn area(&self, display: MonitorMetrics, cards: bool, strip_bottom: Option<f32>) -> ExposeArea {
        let s = display.dpi_scale.max(0.5);
        let r = ExposeRect::from_screen(display.screen_rect);
        let dock = self.look.appearance.dock;
        let dock_room = (dock.icon_size + 24.0 + dock.edge_gap) * s;
        let top = strip_bottom.map_or(64.0 * s, |bottom| (bottom - r.y).max(40.0 * s));
        let (mut left, mut right, mut bottom) = (40.0 * s, 40.0 * s, 32.0 * s);
        match dock.position {
            shell_core::DockPosition::Bottom => bottom += dock_room,
            shell_core::DockPosition::Left => left += dock_room,
            shell_core::DockPosition::Right => right += dock_room,
        }
        if cards {
            bottom += (CARD_DIP + 28.0) * s;
        }
        ExposeArea {
            rect: ExposeRect::new(r.x + left, r.y + top, (r.w - left - right).max(1.0), (r.h - top - bottom).max(1.0)),
            gap: 28.0 * s,
            caption: (CAPTION_HEIGHT_DIP + 10.0) * s,
            max_scale: 0.8,
        }
    }

    /// App Exposé's minimized windows on `display`: a row of cards under `area`.
    fn cards(
        &mut self,
        display: MonitorMetrics,
        area: ExposeArea,
        minimized: Vec<ExposeWindow>,
    ) -> Vec<(ExposeWindow, ExposeRect, Option<Arc<IconBitmap>>)> {
        if minimized.is_empty() {
            return Vec::new();
        }
        let s = display.dpi_scale.max(0.5);
        let strip = ExposeRect::new(area.rect.x, area.rect.bottom() + 18.0 * s, area.rect.w, CARD_DIP * s);
        let rects = layout_minimized_row(minimized.len(), strip, CARD_DIP * s, 20.0 * s);
        minimized
            .into_iter()
            .zip(rects)
            .map(|(window, rect)| {
                let exe = self
                    .windows
                    .iter()
                    .find(|info| info.id == window.id)
                    .map(|info| info.exe_path.clone())
                    .unwrap_or_default();
                let icon = self
                    .icons
                    .entry(exe.clone())
                    .or_insert_with(|| {
                        (!exe.is_empty()).then(|| {
                            Arc::new(crate::icons::extract_path_icon_bitmap(Path::new(&exe), false, 128))
                        })
                    })
                    .clone();
                (window, rect, icon)
            })
            .collect()
    }

    /// The wallpaper of `display`, as it is and blurred darker, made again only when the
    /// wallpaper or the display changed.
    fn backdrops(&mut self, display: MonitorMetrics) -> Backdrops {
        let r = display.screen_rect;
        let key = (r.x, r.y, r.width, r.height);
        let fingerprint = crate::wallpaper::query_monitor_wallpaper(r).fingerprint;
        if let Some((made_from, made)) = self.backdrops.get(&key)
            && *made_from == fingerprint
        {
            return Backdrops { sharp: Arc::clone(&made.sharp), frosted: Arc::clone(&made.frosted) };
        }
        let made = overlay::wallpaper_backdrops(display);
        let backdrops = Backdrops { sharp: Arc::clone(&made.sharp), frosted: Arc::clone(&made.frosted) };
        self.backdrops.insert(key, (fingerprint, made));
        backdrops
    }

    // ---- While open ----------------------------------------------------------------------------

    fn windows_changed(&mut self, windows: Arc<Vec<WindowInfo>>) {
        self.windows = windows;
        let group = self.prefs.group_by_app;
        let Some(session) = &mut self.session else {
            return;
        };
        let app_scope = session.scope.is_app();
        for shown in &mut session.shown {
            let mut changed = false;
            for slot in 0..shown.windows.len() {
                let id = shown.windows[slot].id;
                let alive = self.windows.iter().any(|info| info.id == id && !info.is_minimized)
                    // SAFETY: Plain read.
                    && unsafe { IsWindow(Some(window_query::hwnd(id.0 as isize))) }.as_bool();
                if !alive && !shown.gone[slot] {
                    shown.gone[slot] = true;
                    shown.overlay.place(slot, None);
                    changed = true;
                }
            }
            if changed && !session.closing {
                shown.relayout(group && !app_scope);
            }
        }
        if let Some(Pick::Window(d, slot)) = session.focus
            && session.shown.get(d).is_none_or(|shown| shown.gone[slot])
        {
            session.focus = None;
        }
        self.redecorate();
    }

    fn key(&mut self, vk: u16, shift: bool, ctrl: bool) {
        if ctrl {
            // `Ctrl+←/→`: the desktop beside, as on the Mac, staying in Mission Control.
            let step = if vk == VK_LEFT.0 { -1 } else if vk == VK_RIGHT.0 { 1 } else { 0 };
            let Some(state) = self
                .session
                .as_ref()
                .filter(|session| !session.closing)
                .and_then(|session| session.spaces.as_ref())
                .filter(|state| !state.busy)
            else {
                return;
            };
            let to = state.spaces.current as isize + step;
            if step != 0 && to >= 0 && (to as usize) < state.spaces.len() {
                let steps = steps_to(state.spaces.current, to as usize);
                self.press_space_keys(&steps);
            }
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if session.closing {
            return;
        }
        let picks = session.picks();
        let rects: Vec<ExposeRect> = picks.iter().map(|(_, rect)| *rect).collect();
        let at = session.focus.and_then(|focus| picks.iter().position(|(pick, _)| *pick == focus));
        let arrow = match vk {
            v if v == VK_LEFT.0 => Some(ArrowKey::Left),
            v if v == VK_RIGHT.0 => Some(ArrowKey::Right),
            v if v == VK_UP.0 => Some(ArrowKey::Up),
            v if v == VK_DOWN.0 => Some(ArrowKey::Down),
            _ => None,
        };
        if let Some(arrow) = arrow {
            if let Some(next) = step_selection(&rects, at, arrow) {
                session.focus = Some(picks[next].0);
            }
        } else if vk == VK_TAB.0 {
            if let Some(next) = tab_selection(&rects, at, shift) {
                session.focus = Some(picks[next].0);
            }
        } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            let focus = session.focus;
            self.close(focus);
            return;
        } else if vk == VK_ESCAPE.0 {
            self.close(None);
            return;
        }
        self.redecorate();
    }

    fn pointer(&mut self, display: usize, event: Pointer) {
        let Some(session) = &self.session else {
            return;
        };
        if session.closing {
            return;
        }
        let Some(shown) = session.shown.get(display) else {
            return;
        };
        let origin = (shown.overlay.rect().x as f32, shown.overlay.rect().y as f32);
        let to_screen = |(x, y): (f32, f32)| (x + origin.0, y + origin.1);
        let metrics = shown.metrics;
        // The strip along the top first.
        if let Some(state) = &session.spaces {
            let open = state.motion.is_open();
            let band = state.layout(metrics, if open { 1.0 } else { 0.0 });
            let now = state.layout(metrics, state.motion.value());
            let point = match event {
                Pointer::Move(x, y) | Pointer::Down(x, y) | Pointer::Up(x, y) => Some(to_screen((x, y))),
                Pointer::RightUp => None,
            };
            if let Some(point) = point {
                let in_band = point.1 < band.bottom;
                let hit = in_band.then(|| hit_strip(&now, point, state.hovered)).flatten();
                let hovered = match hit {
                    Some(StripHit::Space(i) | StripHit::Remove(i)) => Some(i),
                    _ => None,
                };
                let leaves = open && point.1 > band.bottom + 24.0 * metrics.dpi_scale;
                let pressed = state.press;
                match event {
                    Pointer::Move(..) => {
                        if in_band {
                            self.set_strip_open(true);
                            self.strip_hover(hovered);
                            if let Some(session) = &mut self.session
                                && session.focus.is_some()
                            {
                                session.focus = None;
                                self.redecorate();
                            }
                            return;
                        }
                        if leaves {
                            self.set_strip_open(false);
                        }
                        self.strip_hover(None);
                    }
                    Pointer::Down(..) if in_band => {
                        if let Some(state) = self.session.as_mut().and_then(|s| s.spaces.as_mut()) {
                            state.press = hit;
                        }
                        return;
                    }
                    Pointer::Up(..) if pressed.is_some() => {
                        if let Some(state) = self.session.as_mut().and_then(|s| s.spaces.as_mut()) {
                            state.press = None;
                        }
                        if let Some(hit) = hit.filter(|hit| Some(*hit) == pressed) {
                            self.strip_action(hit);
                        }
                        return;
                    }
                    _ => {}
                }
            }
        }
        let Some(session) = &mut self.session else {
            return;
        };
        match event {
            Pointer::Move(x, y) => {
                // While the windows still go out, the pointer may wait for them.
                if session.is_open() {
                    let hit = session.hit(display, to_screen((x, y)));
                    if hit != session.focus {
                        session.focus = hit;
                        self.redecorate();
                    }
                }
            }
            Pointer::Down(x, y) => {
                session.press = Some(session.hit(display, to_screen((x, y))));
            }
            Pointer::Up(x, y) => {
                let Some(pressed) = session.press.take() else {
                    return;
                };
                let hit = session.hit(display, to_screen((x, y)));
                if hit == pressed {
                    // A window: it comes back in front. The wallpaper: back to the windows.
                    self.close(hit);
                }
            }
            Pointer::RightUp => {}
        }
    }

    // ---- Spaces ----------------------------------------------------------------------------------

    /// The pointer is on desktop `hovered` of the strip, or on none.
    fn strip_hover(&mut self, hovered: Option<usize>) {
        if let Some(state) = self.session.as_mut().and_then(|s| s.spaces.as_mut())
            && state.hovered != hovered
        {
            state.hovered = hovered;
            self.redecorate();
        }
    }

    /// Opens or closes the strip, and the windows make room for it or take it back.
    fn set_strip_open(&mut self, open: bool) {
        let group = self.prefs.group_by_app;
        let Some(session) = &self.session else {
            return;
        };
        let Some(state) = &session.spaces else {
            return;
        };
        if state.motion.is_open() == open {
            return;
        }
        let target = if open { 1.0 } else { 0.0 };
        let areas: Vec<ExposeArea> = session
            .shown
            .iter()
            .map(|shown| {
                let bottom = state.layout(shown.metrics, target).bottom;
                self.area(shown.metrics, !shown.cards.is_empty(), Some(bottom))
            })
            .collect();
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(state) = &mut session.spaces {
            state.motion.set_open(open);
        }
        for (shown, area) in session.shown.iter_mut().zip(areas) {
            shown.area = area;
            shown.relayout(group);
        }
    }

    fn strip_action(&mut self, hit: StripHit) {
        let Some(state) = self.session.as_ref().and_then(|s| s.spaces.as_ref()) else {
            return;
        };
        if state.busy {
            // Windows is not through with the last: one at a time.
            return;
        }
        let (count, current) = (state.spaces.len(), state.spaces.current);
        match hit {
            // The one in front: back to its windows. Another: there, and out of Mission Control.
            StripHit::Space(i) if i == current => self.close(None),
            StripHit::Space(i) => {
                self.press_space_keys(&steps_to(current, i));
                self.leave();
            }
            StripHit::Add => self.press_space_keys(&add_steps(count, current)),
            StripHit::Remove(i) => {
                let Some((steps, _)) = remove_steps(count, current, i) else {
                    return;
                };
                self.press_space_keys(&steps);
                if i == current {
                    // Its windows went to the desktop beside, which Windows is on now.
                    self.leave();
                }
            }
        }
    }

    /// Presses Windows' desktop keys for `steps`, under Mission Control, and takes what comes in
    /// front meanwhile as its own doing. Never in a test on a display of its own.
    fn press_space_keys(&mut self, steps: &[shell_core::SpaceStep]) {
        if steps.is_empty() {
            return;
        }
        if let Some(state) = self.session.as_mut().and_then(|s| s.spaces.as_mut()) {
            state.busy = true;
        }
        // The pictures go out of sight before the first key.
        self.tick(0.0);
        if self.confined.is_some() {
            crate::shell_diag(&format!("mission control: desktop keys left out in a test: {steps:?}"));
            // SAFETY: Posts to this thread's own window.
            let _ = unsafe { PostMessageW(Some(self.service), WM_MC_KEYS_DONE, WPARAM(0), LPARAM(0)) };
            return;
        }
        spaces::press(steps.to_vec(), self.service, WM_MC_KEYS_DONE);
    }

    /// Out of Mission Control to another desktop: what it showed is of the one before, so it is
    /// gone at once, and the blurred wallpaper fades over the desktop now in front.
    fn leave(&mut self) {
        let reduce = self.look.appearance.reduce_motion;
        let Some(session) = &mut self.session else {
            return;
        };
        session.closing = true;
        session.focus = None;
        session._keys = None;
        for shown in &mut session.shown {
            for slot in 0..shown.windows.len() {
                shown.gone[slot] = true;
                shown.overlay.place(slot, None);
            }
            shown.overlay.hide_base();
            if reduce {
                shown.motion.snap_closed();
            } else {
                shown.motion.close();
            }
        }
        self.redecorate();
        self.tick(0.0);
    }

    /// Windows settled after the desktops changed or another window came in front (`came`):
    /// another desktop in front shows its windows; an app in front closes it; else the strip
    /// shows the desktops as they are now. Looked at once, however many changes led here.
    fn settled(&mut self, came: bool) {
        let shell_pid = self.shell_pid;
        let windows = Arc::clone(&self.windows);
        let Some(session) = &mut self.session else {
            return;
        };
        session.settle = None;
        if session.closing {
            return;
        }
        let Some(state) = &mut session.spaces else {
            if came {
                self.close(None);
            }
            return;
        };
        let fresh = spaces::read_spaces();
        let before = state.spaces.current_id();
        let now = fresh.current_id();
        // With one desktop Windows names none: no id is no move.
        let moved = before.zip(now).is_some_and(|(a, b)| a != b && a != [0; 16] && b != [0; 16]);
        state.set_spaces(fresh);
        if moved {
            let open = state.motion.is_open();
            let scope = session.scope.clone();
            self.open_with(scope, true, open);
            return;
        }
        if came && !state.is_quiet() {
            self.close(None);
            return;
        }
        let metrics: Vec<MonitorMetrics> = session.shown.iter().map(|shown| shown.metrics).collect();
        state.find_windows(&windows, shell_pid, &metrics);
        self.request_pictures();
        self.redecorate();
    }

    /// Asks for the pictures of the desktops that have a wallpaper of their own, and makes the
    /// one of the display's own.
    fn request_pictures(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(state) = &session.spaces else {
            return;
        };
        let Some(first) = session.shown.first() else {
            return;
        };
        let tile = state.layout(first.metrics, 1.0).tiles.first().copied().unwrap_or_default();
        let size = (tile.w.round().max(1.0) as u32, tile.h.round().max(1.0) as u32);
        let bounds = first.metrics.screen_rect;
        let wanted: Vec<String> = state
            .paths
            .iter()
            .flatten()
            .filter(|path| !self.pictures.contains_key(*path) && !self.pictures_pending.contains(*path))
            .cloned()
            .collect();
        let displays: Vec<MonitorMetrics> = session.shown.iter().map(|shown| shown.metrics).collect();
        for metrics in displays {
            let key = display_picture_key(metrics.screen_rect);
            if self.pictures.contains_key(&key) {
                continue;
            }
            let r = metrics.screen_rect;
            if let Some((_, made)) = self.backdrops.get(&(r.x, r.y, r.width, r.height)) {
                let pixels = spaces::shrink(&made.sharp, (r.width as u32, r.height as u32), size);
                self.pictures.insert(key.clone(), Arc::new(spaces::Picture { path: key, size, pixels }));
            }
        }
        if wanted.is_empty() {
            return;
        }
        self.pictures_pending.extend(wanted.iter().cloned());
        spaces::make_pictures(wanted, size, bounds, self.picture_tx.clone(), self.service, WM_MC_PICTURE);
    }

    /// Every window back to its place; `chosen` comes forward.
    fn close(&mut self, chosen: Option<Pick>) {
        let reduce = self.look.appearance.reduce_motion;
        let Some(session) = &mut self.session else {
            return;
        };
        if session.closing {
            return;
        }
        session.closing = true;
        session.focus = None;
        // The keys go back to the app at once.
        session._keys = None;
        match chosen {
            Some(Pick::Window(d, slot)) => {
                if let Some(window) = session.window_of(Pick::Window(d, slot)) {
                    let id = window.id;
                    session.shown[d].overlay.raise(slot);
                    let _ = self.action_tx.send(MissionAction::Activate(id));
                    self.dock_wake.wake();
                }
            }
            Some(pick @ Pick::Card(..)) => session.after = session.window_of(pick).map(|w| w.id),
            None => {}
        }
        for shown in &mut session.shown {
            if reduce {
                shown.motion.snap_closed();
            } else {
                shown.motion.close();
            }
        }
        self.redecorate();
        self.tick(0.0);
    }

    /// The ring and the name of the window the pointer or the keys are on, and the cards.
    fn redecorate(&mut self) {
        let dark = self.look.theme.mode.is_dark();
        let accent = self.look.appearance.accent.rgb();
        let pictures = &self.pictures;
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(state) = &session.spaces {
            for (d, shown) in session.shown.iter_mut().enumerate() {
                let current = state.spaces.current;
                let paint = StripPaint {
                    layout: state.layout(shown.metrics, state.motion.value()),
                    names: state.names.clone(),
                    current,
                    hovered: state.hovered,
                    pictures: (0..state.spaces.len())
                        .map(|i| {
                            // Without a wallpaper of its own, a desktop has the display's.
                            let own = (i != current).then(|| state.paths.get(i).cloned().flatten()).flatten();
                            let key = own.unwrap_or_else(|| display_picture_key(shown.metrics.screen_rect));
                            pictures.get(&key).cloned()
                        })
                        .collect(),
                    windows: state.windows.iter().map(|on| on.get(d).cloned().unwrap_or_default()).collect(),
                    windows_hidden: state.busy,
                    accent,
                };
                shown.overlay.set_strip(&paint);
            }
        }
        let open = session.is_open();
        let focus = session.focus;
        for (d, shown) in session.shown.iter_mut().enumerate() {
            let hovered = match focus {
                Some(Pick::Window(fd, slot)) if fd == d && open => Some(slot),
                _ => None,
            };
            shown.motion.set_hover(hovered);
            let ring = hovered.and_then(|slot| {
                let rect = shown.rect(slot)?;
                Some((rect, shown.windows[slot].title.clone()))
            });
            let cards = shown
                .cards
                .iter()
                .enumerate()
                .map(|(c, (window, rect, icon))| Card {
                    rect: *rect,
                    title: window.title.clone(),
                    icon: icon.clone(),
                    lit: !session.closing && focus == Some(Pick::Card(d, c)),
                })
                .collect();
            shown.overlay.set_decor(&Decor { ring, cards, dark, accent });
        }
    }

    /// One frame: every window where it is now, the backdrop as opaque as it is.
    fn tick(&mut self, dt: f32) {
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(state) = &mut session.spaces {
            state.motion.step(dt);
        }
        // While Windows goes to another desktop and back for Mission Control (adding one, or
        // taking one away), the windows' pictures would follow them out and back: out of sight
        // until Windows is through.
        let hidden = session.spaces.as_ref().is_some_and(|state| state.busy);
        for shown in &mut session.shown {
            shown.motion.step(dt);
            for slot in 0..shown.windows.len() {
                let place = shown.rect(slot).filter(|_| !hidden);
                shown.overlay.place(slot, place);
            }
            shown.overlay.set_opacity(shown.motion.backdrop());
        }
        let done = session.closing
            && session.shown.iter().all(|shown| shown.motion.phase() == ExposePhase::Closed);
        if done {
            let after = session.after;
            self.session = None;
            // The windows are seen again where they are: the glass looks at them anew.
            self.glass.request_visual_refresh();
            if let Some(id) = after {
                self.emit(MissionAction::Activate(id));
            }
            return;
        }
        if !session.told_open && session.is_open() && !session.moving() {
            // All there, the blurred wallpaper opaque: what the glass shows from now on.
            session.told_open = true;
            self.glass.request_visual_refresh();
        }
        // The ring shows once the windows are there, and follows the one that grows.
        self.redecorate();
    }

    // ---- The Desktop corner ----------------------------------------------------------------------

    fn desktop(&mut self) {
        let z = z_order();
        let mut shown: Vec<(usize, WindowId)> = self
            .windows
            .iter()
            .filter(|info| should_show_in_dock(info, self.shell_pid))
            .filter_map(|info| {
                let hwnd = window_query::hwnd(info.id.0 as isize);
                // SAFETY: Plain reads.
                let showing = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
                showing.then(|| (z.get(&(info.id.0 as isize)).copied().unwrap_or(usize::MAX), info.id))
            })
            .collect();
        shown.sort_by_key(|(z, _)| *z);
        let shown: Vec<WindowId> = shown.into_iter().map(|(_, id)| id).collect();
        let minimized: Vec<WindowId> = self
            .windows
            .iter()
            // SAFETY: Plain read.
            .filter(|info| unsafe { IsIconic(window_query::hwnd(info.id.0 as isize)) }.as_bool())
            .map(|info| info.id)
            .collect();
        match self.peek.toggle(&shown, &minimized) {
            PeekStep::PutAway(windows) => {
                for id in windows {
                    // SAFETY: Asks the window to minimize, without waiting for its app.
                    let _ = unsafe { ShowWindowAsync(window_query::hwnd(id.0 as isize), SW_SHOWMINNOACTIVE) };
                }
            }
            PeekStep::BringBack(windows) => {
                let front = windows.last().copied();
                for id in windows {
                    // SAFETY: As above: back to how it was, without taking the keyboard.
                    let _ = unsafe { ShowWindowAsync(window_query::hwnd(id.0 as isize), SW_SHOWNOACTIVATE) };
                }
                if let Some(front) = front {
                    self.emit(MissionAction::Activate(front));
                }
            }
        }
    }
}

/// How long a frame of motion lasts: whole refreshes, not the time since the last one was drawn
/// (the thread wakes a little early or late, and a motion stepped by that moves unevenly).
/// `carry` keeps what was rounded off, so a missed refresh is made up for.
fn refresh_dt(elapsed: f32, period: f32, carry: &mut f32) -> f32 {
    let due = elapsed + *carry;
    let dt = (due / period).round().max(1.0) * period;
    *carry = (due - dt).clamp(-0.5 * period, 0.5 * period);
    dt.min(0.05)
}

/// Where the picture of the desktop in front, from the wallpaper of the display at `r`, is kept.
fn display_picture_key(r: ScreenRect) -> String {
    format!("display:{},{},{},{}", r.x, r.y, r.width, r.height)
}

/// The keys of [`MissionControlKeys`]: Mission Control's, then App Exposé's.
fn hotkey_bindings(keys: MissionControlKeys) -> Option<[(HOT_KEY_MODIFIERS, u32); 2]> {
    let up = u32::from(VK_UP.0);
    let down = u32::from(VK_DOWN.0);
    let f3 = u32::from(VK_F3.0);
    Some(match keys {
        MissionControlKeys::CtrlArrows => [(MOD_CONTROL, up), (MOD_CONTROL, down)],
        MissionControlKeys::CtrlWinArrows => [(MOD_CONTROL | MOD_WIN, up), (MOD_CONTROL | MOD_WIN, down)],
        MissionControlKeys::FunctionKey => [(HOT_KEY_MODIFIERS(0), f3), (MOD_CONTROL, f3)],
        MissionControlKeys::Off => return None,
    })
}

fn pointer_at() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: Plain read into a local.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

fn pointer_display() -> Option<MonitorMetrics> {
    let (x, y) = pointer_at();
    all_monitors_metrics()
        .into_iter()
        .map(|m| m.metrics)
        .find(|m| m.screen_rect.contains(x, y))
}

/// Every top-level window's place from the front (0 is the frontmost), by its raw handle.
fn z_order() -> HashMap<isize, usize> {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` below, alive for the whole enumeration.
        let found = unsafe { &mut *(data.0 as *mut Vec<isize>) };
        found.push(hwnd.0 as isize);
        true.into()
    }
    let mut found: Vec<isize> = Vec::with_capacity(256);
    // SAFETY: The callback only pushes into `found`.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    found.into_iter().enumerate().map(|(z, raw)| (raw, z)).collect()
}

/// Mako's Docks that show: Mission Control goes right under them.
fn dock_windows() -> Vec<HWND> {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` below, alive for the whole enumeration.
        let found = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        if window_query::is_own_window(hwnd) && window_query::class_name(hwnd) == "MakoShellDockWindow" {
            found.push(hwnd);
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: The callback only pushes into `found`.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    found
}

/// Whether the window in front fills the display the pointer is on, as a game or a film does.
/// One on another display leaves this one's corners alone.
fn full_screen_under_pointer() -> bool {
    pointer_display().is_some_and(|m| crate::dock_edge::full_screen_window(m.screen_rect, None).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_choice_but_none_has_two_distinct_bindings() {
        for keys in MissionControlKeys::ALL {
            match hotkey_bindings(keys) {
                Some([mission, app]) => assert_ne!(mission, app, "{keys:?}"),
                None => assert_eq!(keys, MissionControlKeys::Off),
            }
        }
        // The Mac's: Ctrl+Up opens Mission Control, Ctrl+Down the app's windows.
        let [mission, app] = hotkey_bindings(MissionControlKeys::CtrlArrows).unwrap();
        assert_eq!(mission, (MOD_CONTROL, u32::from(VK_UP.0)));
        assert_eq!(app, (MOD_CONTROL, u32::from(VK_DOWN.0)));
    }

    // ---- Live, on the second display ---------------------------------------------------------

    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, PAINTSTRUCT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWLP_USERDATA, GetWindowLongPtrW, SW_SHOWMINNOACTIVE as MIN, SetWindowLongPtrW, ShowWindow,
        WM_PAINT, WS_CAPTION, WS_EX_TOOLWINDOW as TOOL, WS_OVERLAPPEDWINDOW,
    };

    unsafe extern "system" fn probe_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_PAINT {
            // SAFETY: Paints this test's own window in its colour.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let color = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(color));
                FillRect(dc, &ps.rcPaint, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                let _ = EndPaint(hwnd, &ps);
            }
            return LRESULT(0);
        }
        // SAFETY: Default handling.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn pump_for(ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            let mut msg = MSG::default();
            // SAFETY: This test thread's own messages.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Windows of this test's own on the display at `r`, two apps' (one window minimized), and
    /// what the tracker would know of them.
    fn probes_on(r: ScreenRect) -> (Vec<HWND>, Vec<WindowInfo>) {
        // SAFETY: Registers the probe class and makes this test's own windows.
        let probes: Vec<(HWND, &str, &str)> = unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(probe_proc),
                hInstance: module.into(),
                lpszClassName: w!("MakoMissionProbe"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let specs = [
                (0.04, 0.06, 0.62, 0.62, 0x00D0_7A2A, "Probe One", "probe-a"),
                (0.30, 0.18, 0.60, 0.55, 0x0030_A860, "Probe Two", "probe-b"),
                (0.12, 0.38, 0.50, 0.50, 0x00A0_40C8, "Probe Three", "probe-a"),
                (0.45, 0.30, 0.40, 0.45, 0x0020_A0E0, "Probe Four", "probe-b"),
                (0.20, 0.20, 0.40, 0.40, 0x0060_6060, "Probe Minimized", "probe-a"),
            ];
            specs
                .iter()
                .enumerate()
                .map(|(i, (fx, fy, fw, fh, color, title, app))| {
                    let title16: Vec<u16> = title.encode_utf16().chain([0]).collect();
                    let hwnd = CreateWindowExW(
                        TOOL,
                        w!("MakoMissionProbe"),
                        PCWSTR(title16.as_ptr()),
                        WS_OVERLAPPEDWINDOW | WS_CAPTION,
                        r.x + (r.width as f32 * fx) as i32,
                        r.y + (r.height as f32 * fy) as i32,
                        (r.width as f32 * fw) as i32,
                        (r.height as f32 * fh) as i32,
                        None,
                        None,
                        Some(module.into()),
                        None,
                    )
                    .unwrap();
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, *color as isize);
                    let _ = ShowWindow(hwnd, if i == 4 { MIN } else { SW_SHOWNOACTIVATE });
                    (hwnd, *title, *app)
                })
                .collect()
        };
        pump_for(600);
        let infos: Vec<WindowInfo> = probes
            .iter()
            .map(|(hwnd, title, app)| WindowInfo {
                id: WindowId(hwnd.0 as u64),
                title: (*title).to_string(),
                exe_path: format!("C:\\Probe\\{app}.exe"),
                app_id: (*app).to_string(),
                class_name: "MakoMissionProbe".into(),
                pid: 1,
                is_visible: true,
                is_minimized: false,
                is_focused: false,
                is_tool_window: false,
                is_app_window: true,
                is_cloaked: false,
                has_owner: false,
                is_no_activate: false,
                is_bare_popup: false,
                is_topmost: false,
            })
            .collect();
        (probes.iter().map(|(hwnd, ..)| *hwnd).collect(), infos)
    }

    fn test_look() -> AlertLook {
        let mut appearance = shell_core::Appearance::default();
        appearance.mission_control.keys = MissionControlKeys::Off;
        AlertLook { appearance, theme: shell_core::DockTheme::dark() }
    }

    /// Opens Mission Control and App Exposé over windows of its own on the display left of the
    /// main one (x < 0), walks them with the keys, picks one and closes. Takes no key of the
    /// user's, registers none, steals no focus, and shows nothing on the main display. Film it
    /// with `ffmpeg -f lavfi -i ddagrab=output_idx=1`.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn live_on_the_second_display() {
        let Some(second) = all_monitors_metrics()
            .into_iter()
            .map(|m| m.metrics)
            .find(|m| m.screen_rect.x < 0)
        else {
            eprintln!("no display left of the main one");
            return;
        };
        let r = second.screen_rect;
        let (probes, infos) = probes_on(r);
        let (tx, rx) = mpsc::channel();
        let glass = GlassCaptures::default();
        let service =
            MissionControlService::start(test_look(), 0, Arc::new(infos), glass, tx, DockWakeHandle(0))
                .unwrap();
        service.confine(Some(r));
        let key = |vk: u16| {
            // SAFETY: Posts a key to the service's own window, as its hook would.
            let _ = unsafe {
                PostMessageW(
                    Some(window_query::hwnd(service.service_window())),
                    WM_MC_KEY,
                    WPARAM(usize::from(vk)),
                    LPARAM(0),
                )
            };
        };
        pump_for(1500);
        // Mission Control: out, the ring along two windows, back with the second.
        service.request(MissionRequest::Toggle);
        pump_for(1200);
        key(VK_RIGHT.0);
        pump_for(700);
        key(VK_RIGHT.0);
        pump_for(700);
        key(VK_DOWN.0);
        pump_for(700);
        key(VK_RETURN.0);
        pump_for(1000);
        let picked = rx.try_iter().collect::<Vec<_>>();
        assert!(matches!(picked.as_slice(), [MissionAction::Activate(_)]), "{picked:?}");
        // Again, and Esc.
        service.request(MissionRequest::Toggle);
        pump_for(1200);
        key(VK_ESCAPE.0);
        pump_for(1000);
        assert!(rx.try_iter().next().is_none(), "Esc picks nothing");
        // App Exposé of probe-a: two windows and the minimized one's card.
        service.request(MissionRequest::AppWindows(Some("probe-a".into())));
        pump_for(1200);
        key(VK_TAB.0);
        pump_for(500);
        key(VK_TAB.0);
        pump_for(500);
        key(VK_TAB.0);
        pump_for(900);
        key(VK_ESCAPE.0);
        pump_for(1000);
        drop(service);
        for hwnd in probes {
            // SAFETY: This test's own windows.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    /// The island is over the Docks and Mission Control right under them, so it stayed over it, with
    /// the window it is pressed in where the desktops are. On the display left of the main one, with a
    /// window in the Dock's place: the island goes as Mission Control opens and is back as it closes.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn the_island_is_not_over_mission_control_on_the_second_display() {
        let displays = all_monitors_metrics();
        let Some(second) = displays.iter().map(|m| m.metrics).find(|m| m.screen_rect.x < 0) else {
            eprintln!("no display left of the main one");
            return;
        };
        let r = second.screen_rect;
        let (probes, infos) = probes_on(r);
        // SAFETY: Registers a class of this test's own and makes one window of it.
        let dock = unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(probe_proc),
                hInstance: module.into(),
                lpszClassName: w!("MakoShellDockWindow"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let style = TOOL | windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;
            let (x, y) = (r.x + r.width / 3, r.y + r.height - 70);
            let (class, wide) = (w!("MakoShellDockWindow"), r.width / 3);
            CreateWindowExW(style, class, w!(""), WS_POPUP, x, y, wide, 60, None, None, None, None).unwrap()
        };
        // SAFETY: This test's own window.
        let _ = unsafe { ShowWindow(dock, SW_SHOWNOACTIVATE) };

        let mut look = test_look();
        look.appearance.island.enabled = true;
        look.appearance.island.hide = shell_core::MenuBarHideMode::Never;
        let island = crate::island::IslandService::start_on(look.clone(), None, None, Some(second)).unwrap();
        let (tx, _rx) = mpsc::channel();
        let glass = GlassCaptures::default();
        let service =
            MissionControlService::start(look, 0, Arc::new(infos), glass, tx, DockWakeHandle(0)).unwrap();
        service.confine(Some(r));
        pump_for(1500);
        let there = || crate::island::lowest_window().is_some();
        let before = there();
        let mut during = Vec::new();
        for scope in [MissionRequest::Toggle, MissionRequest::AppWindows(Some("probe-a".into()))] {
            service.request(scope);
            pump_for(1200);
            let open = there();
            service.request(MissionRequest::Close);
            pump_for(1200);
            during.push((open, there()));
        }
        drop((service, island));
        for hwnd in probes.into_iter().chain([dock]) {
            // SAFETY: This test's own windows.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        assert!(before, "there to begin with");
        assert_eq!(during, [(false, true), (false, true)], "(while it is open, once it is closed)");
    }

    /// The colour at the middle of a capture's latest crop.
    fn crop_center(
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        frame: &crate::dock_capture::CaptureFrame,
    ) -> Option<(u8, u8, u8)> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_STAGING,
        };
        let tex = frame.crop.open(device).ok()?;
        let mutex: windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex = tex.cast().ok()?;
        let _lock = crate::dock_capture::CropLock::acquire(&mutex).ok()??;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Reads of this test's own textures.
        unsafe {
            tex.GetDesc(&mut desc);
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                MipLevels: 1,
                ArraySize: 1,
                ..desc
            };
            let mut staging = None;
            device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            context.CopyResource(&staging, &tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
            let (cx, cy) = ((frame.region.width / 2) as usize, (frame.region.height / 2) as usize);
            let px = *mapped.pData.cast::<u8>().add(cy * mapped.RowPitch as usize).cast::<u32>().add(cx);
            context.Unmap(&staging, 0);
            Some((((px >> 16) & 0xFF) as u8, ((px >> 8) & 0xFF) as u8, (px & 0xFF) as u8))
        }
    }

    fn near((a, b, c): (u8, u8, u8), (x, y, z): (u8, u8, u8), within: i32) -> bool {
        [(a, x), (b, y), (c, z)]
            .iter()
            .all(|(p, q)| (i32::from(*p) - i32::from(*q)).abs() <= within)
    }

    /// What the glass of a Dock along the bottom of the second display sees through its capture:
    /// a white window behind it, then, with Mission Control open, its blurred wallpaper there,
    /// then the white window again. Shows windows on that display only, and takes no key.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn the_glass_sees_mission_controls_wallpaper_on_the_second_display() {
        use crate::dock_capture::DockCapture;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_NONE, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
        };
        let Some(second) = all_monitors_metrics()
            .into_iter()
            .map(|m| m.metrics)
            .find(|m| m.screen_rect.x < 0)
        else {
            eprintln!("no display left of the main one");
            return;
        };
        let r = second.screen_rect;
        let (mut probes, mut infos) = probes_on(r);
        // SAFETY: Registers this test's classes and makes its own windows.
        let (floor, dock) = unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(probe_proc),
                hInstance: module.into(),
                lpszClassName: w!("MakoShellDockWindow"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            // A white window along the bottom, where the windows never go in Mission Control.
            let floor = CreateWindowExW(
                TOOL,
                w!("MakoMissionProbe"),
                w!("Probe Floor"),
                WS_POPUP,
                r.x,
                r.bottom() - 160,
                r.width,
                160,
                None,
                None,
                Some(module.into()),
                None,
            )
            .unwrap();
            SetWindowLongPtrW(floor, GWLP_USERDATA, 0x00F0_F0F0);
            let _ = ShowWindow(floor, SW_SHOWNOACTIVATE);
            // A stand-in Dock over it, whose glass looks through the capture.
            let dock = CreateWindowExW(
                WS_EX_TOPMOST | TOOL | WS_EX_NOACTIVATE,
                w!("MakoShellDockWindow"),
                w!("Probe Dock"),
                WS_POPUP,
                r.x + r.width / 2 - 200,
                r.bottom() - 80,
                400,
                60,
                None,
                None,
                Some(module.into()),
                None,
            )
            .unwrap();
            SetWindowLongPtrW(dock, GWLP_USERDATA, 0x00FF_00FF);
            let _ = SetWindowDisplayAffinity(dock, WDA_NONE);
            let _ = ShowWindow(dock, SW_SHOWNOACTIVATE);
            (floor, dock)
        };
        assert!(crate::probe_dwm_visual::set_excluded_from_live_preview(dock, true));
        let mut floor_info = infos[1].clone();
        floor_info.id = WindowId(floor.0 as u64);
        floor_info.title = "Probe Floor".into();
        infos.push(floor_info);
        probes.push(floor);
        pump_for(400);

        let dock_rect = ScreenRect::new(r.x + r.width / 2 - 200, r.bottom() - 80, 400, 60);
        let Some(adapter) = crate::dock_capture::adapter_for_rect(dock_rect) else {
            return;
        };
        let Some((device, context)) = crate::dcomp::DCompContext::create_hardware(Some(&adapter)) else {
            return;
        };
        let Ok(capture) = DockCapture::start_dwm_visual(dock, &[], adapter) else {
            eprintln!("no DWM visual capture on this Windows");
            return;
        };
        capture.request(dock_rect, (400, 60));
        let glass = GlassCaptures::default();
        glass.set(vec![capture.source()]);
        let seen = |ms: u64| {
            let mut last = None;
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                pump_for(40);
                if let Some(Some(rgb)) =
                    capture.with_frame(false, |frame| frame.and_then(|f| crop_center(&device, &context, f)))
                {
                    last = Some(rgb);
                }
            }
            last
        };
        let before = seen(1500).expect("a first frame");
        assert!(near(before, (240, 240, 240), 12), "the white window behind the Dock: {before:?}");

        let (tx, _rx) = mpsc::channel();
        let service =
            MissionControlService::start(test_look(), 0, Arc::new(infos), glass, tx, DockWakeHandle(0))
                .unwrap();
        service.confine(Some(r));
        pump_for(300);
        service.request(MissionRequest::Toggle);
        let during = seen(1500).expect("a frame with Mission Control open");
        let backdrops = overlay::wallpaper_backdrops(second);
        let (cx, cy) = (dock_rect.x + 200 - r.x, dock_rect.y + 30 - r.y);
        let px = backdrops.frosted[cy as usize * r.width as usize + cx as usize];
        let frosted = (((px >> 16) & 0xFF) as u8, ((px >> 8) & 0xFF) as u8, (px & 0xFF) as u8);
        assert!(near(during, frosted, 16), "the blurred wallpaper {frosted:?}, seen {during:?}");

        service.request(MissionRequest::Toggle);
        let after = seen(1500).expect("a frame once it closed");
        assert!(near(after, before, 12), "the white window again: {after:?}");

        drop(service);
        drop(capture);
        // SAFETY: This test's own windows.
        unsafe {
            let _ = DestroyWindow(dock);
            for hwnd in probes {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    /// Mission Control's own windows on the display at `r` (this test's process).
    fn mission_windows(r: ScreenRect) -> Vec<HWND> {
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the `Vec` below, alive for the whole enumeration.
            let found = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
            if window_query::is_own_window(hwnd) && window_query::class_name(hwnd) == "MakoMissionControl" {
                found.push(hwnd);
            }
            true.into()
        }
        let mut found: Vec<HWND> = Vec::new();
        // SAFETY: The callback only pushes into `found`.
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
        found.retain(|hwnd| window_query::window_rect(*hwnd).is_some_and(|w| w.x == r.x && w.y == r.y));
        found
    }

    /// Mission Control's Spaces strip on the display left of the main one, with three desktops
    /// made up for it (no real one is made, gone to or taken away: the keys are left out in a
    /// test): the pointer (posted, the user's own never moves) comes to the top and it opens, the
    /// windows go down; on a desktop, its cross; away, and it closes; a click on another desktop,
    /// and Mission Control fades out. Film it with `ffmpeg -f lavfi -i ddagrab=output_idx=1`.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn spaces_on_the_second_display() {
        let Some(second) = all_monitors_metrics()
            .into_iter()
            .map(|m| m.metrics)
            .find(|m| m.screen_rect.x < 0)
        else {
            eprintln!("no display left of the main one");
            return;
        };
        let r = second.screen_rect;
        let _com = crate::tracker::ComStaGuard::init();
        let (probes, infos) = probes_on(r);
        // The probes' own desktop is the middle one of three.
        let here = spaces::DesktopOf::new().of(probes[0]).unwrap_or([7; 16]);
        *spaces::TEST_SPACES.lock().unwrap() = Some(Spaces {
            ids: vec![[1; 16], here, [3; 16]],
            current: 1,
            names: vec![None, None, None],
        });
        let (tx, _rx) = mpsc::channel();
        let service =
            MissionControlService::start(test_look(), 0, Arc::new(infos), GlassCaptures::default(), tx, DockWakeHandle(0))
                .unwrap();
        service.confine(Some(r));
        pump_for(1200);
        service.request(MissionRequest::Toggle);
        pump_for(1200);
        let s = second.dpi_scale;
        let post = |x: f32, y: f32, msg: u32| {
            if let Some(hwnd) = mission_windows(r).first() {
                let at = ((y as isize) << 16) | (x as isize & 0xFFFF);
                // SAFETY: Posts to Mission Control's own window, as Windows would.
                let _ = unsafe { PostMessageW(Some(*hwnd), msg, WPARAM(0), LPARAM(at)) };
            }
        };
        let w = r.width as f32;
        // To the top: it opens.
        post(w * 0.5, 14.0 * s, WM_MOUSEMOVE);
        pump_for(900);
        // Onto the first desktop's picture: its cross.
        let open = layout_strip(3, ExposeRect::from_screen(r), s, 1.0);
        let first = open.tiles[0];
        post(first.center().0 - r.x as f32, first.center().1 - r.y as f32, WM_MOUSEMOVE);
        pump_for(900);
        // Away: it closes.
        post(w * 0.5, r.height as f32 * 0.6, WM_MOUSEMOVE);
        pump_for(900);
        // Up, and `+`: it waits for Windows (here at once) and goes on.
        post(w * 0.5, 14.0 * s, WM_MOUSEMOVE);
        pump_for(500);
        let add = open.add.unwrap().center();
        let (ax, ay) = (add.0 - r.x as f32, add.1 - r.y as f32);
        post(ax, ay, WM_MOUSEMOVE);
        post(ax, ay, WM_LBUTTONDOWN);
        post(ax, ay, WM_LBUTTONUP);
        pump_for(700);
        // `Ctrl+→`: Windows goes to the third desktop (made up here), and Mission Control shows
        // that one's windows, built again over what was there.
        spaces::TEST_SPACES.lock().unwrap().as_mut().unwrap().current = 2;
        let key = |vk: u16, ctrl: bool| {
            // SAFETY: Posts a key to the service's own window, as its hook would.
            let _ = unsafe {
                PostMessageW(
                    Some(window_query::hwnd(service.service_window())),
                    WM_MC_KEY,
                    WPARAM(usize::from(vk)),
                    LPARAM(if ctrl { 2 } else { 0 }),
                )
            };
        };
        key(VK_RIGHT.0, true);
        pump_for(1200);
        assert!(!mission_windows(r).is_empty(), "still open on the other desktop");
        // The keys still work: along the windows, and Esc.
        key(VK_RIGHT.0, false);
        pump_for(400);
        key(VK_ESCAPE.0, false);
        pump_for(1200);
        assert!(mission_windows(r).is_empty(), "Esc still closes it");
        // Again, and a click on the first desktop: Mission Control fades out.
        spaces::TEST_SPACES.lock().unwrap().as_mut().unwrap().current = 1;
        service.request(MissionRequest::Toggle);
        pump_for(1200);
        post(w * 0.5, 14.0 * s, WM_MOUSEMOVE);
        pump_for(700);
        let (x, y) = (first.center().0 - r.x as f32, first.center().1 - r.y as f32);
        post(x, y, WM_MOUSEMOVE);
        pump_for(300);
        post(x, y, WM_LBUTTONDOWN);
        post(x, y, WM_LBUTTONUP);
        pump_for(1200);
        assert!(mission_windows(r).is_empty(), "gone once faded out");
        drop(service);
        *spaces::TEST_SPACES.lock().unwrap() = None;
        for hwnd in probes {
            // SAFETY: This test's own windows.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    /// Whether DWM still draws the picture of a window that is cloaked (as Windows cloaks the
    /// windows of the desktops not in front): a cloaked window's thumbnail on a window beside it,
    /// on the second display, filmed by the caller. Prints nothing; look at the film.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn a_cloaked_windows_picture_on_the_second_display() {
        use windows::Win32::Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE, DWMWA_CLOAK,
            DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUpdateThumbnailProperties,
        };
        let Some(second) = all_monitors_metrics()
            .into_iter()
            .map(|m| m.metrics)
            .find(|m| m.screen_rect.x < 0)
        else {
            return;
        };
        let r = second.screen_rect;
        let (probes, _) = probes_on(r);
        // SAFETY: This test's own windows.
        unsafe {
            let host = CreateWindowExW(
                TOOL,
                w!("MakoMissionProbe"),
                w!("Probe Host"),
                WS_POPUP,
                r.x + 40,
                r.bottom() - 300,
                400,
                260,
                None,
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                None,
            )
            .unwrap();
            SetWindowLongPtrW(host, GWLP_USERDATA, 0x0000_0000);
            let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
            let thumb = DwmRegisterThumbnail(host, probes[0]).unwrap();
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
                rcDestination: windows::Win32::Foundation::RECT { left: 10, top: 10, right: 390, bottom: 250 },
                fVisible: true.into(),
                ..Default::default()
            };
            let _ = DwmUpdateThumbnailProperties(thumb, &props);
            pump_for(1500);
            let cloak: i32 = 1;
            let _ = DwmSetWindowAttribute(probes[0], DWMWA_CLOAK, (&raw const cloak).cast(), 4);
            eprintln!("cloaked");
            pump_for(2500);
            let _ = windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail(thumb);
            let _ = DestroyWindow(host);
            for hwnd in probes {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    /// Prints, for the windows open now, what Mission Control makes of them: whether the Dock's
    /// rules take them, their frame and display, and which desktop Windows says they are on.
    /// Reads only; shows nothing.
    #[test]
    #[ignore = "reads the user's windows"]
    fn what_mission_control_makes_of_the_windows_open_now() {
        use shell_ports::WindowTracker;
        let _com = crate::tracker::ComStaGuard::init();
        let windows = crate::tracker::Win32WindowTracker.list_windows().unwrap();
        let displays: Vec<ScreenRect> = all_monitors_metrics().iter().map(|m| m.metrics.screen_rect).collect();
        let desktop_of = spaces::DesktopOf::new();
        // Mako's own: which desktop Windows puts them on (none: they show on every one).
        unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` is the `Vec` below, alive for the whole enumeration.
            let found = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
            found.push(hwnd);
            true.into()
        }
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: The callback only pushes into `found`.
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut all as isize)) };
        for hwnd in all {
            let class = window_query::class_name(hwnd);
            // SAFETY: Plain read.
            if class.starts_with("Mako") && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                eprintln!("MAKO {class} desk={:?} cloak={}", desktop_of.of(hwnd).map(|id| shell_core::space_key_name(&id)), spaces::cloak_flags(hwnd));
            }
        }
        for info in &windows {
            let hwnd = window_query::hwnd(info.id.0 as isize);
            let frame = window_query::frame_rect(hwnd);
            let display = frame.and_then(|f| shell_core::mission_control::display_of(f, &displays));
            eprintln!(
                "{:?} | {} | app={} class={} pid={} dock={} min={} cloak={} tool={} owner={} noact={} bare={} frame={:?} display={:?} desk={:?}",
                info.title,
                info.exe_path,
                info.app_id,
                info.class_name,
                info.pid,
                should_show_in_dock(info, std::process::id()),
                info.is_minimized,
                spaces::cloak_flags(hwnd),
                info.is_tool_window,
                info.has_owner,
                info.is_no_activate,
                info.is_bare_popup,
                frame,
                display,
                desktop_of.of(hwnd).map(|id| shell_core::space_key_name(&id)),
            );
        }
    }
}
