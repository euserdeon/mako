//! The Finder's traffic lights on the left of other apps' windows, in place of their own
//! buttons (`Settings → Desktop & Dock → Windows`, a beta).
//!
//! Nothing is put into the apps and nothing of their windows is changed. Over each title bar
//! lie a few windows of Mako's:
//!
//! - the lights, at the left end;
//! - a live picture of the piece of the bar that was there, moved right into the free space
//!   after it, with what is pressed on it passed on to the app;
//! - a patch of the bar's own colour over the window's own buttons.
//!
//! Should Mako stop, they go with it and every window is as it was.
//!
//! One thread has all of them. What waits for an app (its picture, its answers, UI Automation)
//! runs on threads of its own, so an app that hangs holds up neither Mako nor other apps. With
//! nothing moving the thread sleeps.

mod along;
mod bare;
mod dress;
mod ghost;
mod home;
mod items;
mod known;
mod paint;
mod pointer;
mod probe;
mod read;
mod stand_in;
mod strip;
mod surface;
mod under;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mako_chrome::TrafficLightRasterCache;
use shell_core::tiling::TileHistory;
use shell_core::{AccentColor, AppExe, ScreenRect, WindowButtonsPreferences, WindowId};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    GetCurrentThreadId, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_CAPTUREEND,
    EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EnumWindows, GA_ROOT, GA_ROOTOWNER,
    GWL_STYLE, GetAncestor, GetForegroundWindow, GetWindowLongW,
    IsIconic, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW,
    PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_NULL, WM_QUIT, WS_CHILD, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};
use windows::core::BOOL;

pub(crate) use self::dress::dress;
use self::known::Known;
use self::items::{Answer, Ask, Item};
use self::pointer::Held;
use self::probe::{wait_for, Com, Look, Probe, Shown, caret_top, look};
pub(crate) use self::stand_in::{hide_clear, show_clear};
use self::strip::{Aside, A_CHANGE, NEW_WINDOW, Opened, Part, Strip};
use self::surface::{Seen, Sink, Surface};
use crate::comp_backdrop::Frosts;
use crate::crew::Crew;
use crate::dpi::{MonitorEntry, all_monitors_metrics};
use crate::msg_wait::join_answering_messages;
use crate::tracker::window_exe_path;
use crate::window::DockWakeHandle;
use crate::window_moves::{WindowMove, WindowMoves};
use crate::window_query::{frame_rect, 
    alive, class_name, is_app_window, is_cloaked, is_own_window, window_pid, window_rect,
};

/// How long after a press a menu still comes from it.
const MENU_AFTER: Duration = Duration::from_millis(1200);
/// Two readings have to agree; this many may not before it waits for the next change.
const MOST_READS: u8 = 14;
/// How long a bar with tabs is left alone after something happened in it.
const TABS_SETTLE_MS: u64 = 1200;
/// How long a live-mirrored bar (`catches()`) waits after a click before re-probing, so `PrintWindow`
/// and `WM_NCHITTEST` do not stall the app while a dropdown menu is opening.
const CATCHES_SETTLE_MS: u64 = 450;
/// Minimum time a 2-step popup stays cloaked while finishing its initial layout and first paint.
const POPUP_SETTLE_MIN: Duration = Duration::from_millis(65);
/// Extra quiet time after an app snaps a cloaked popup back to its unshifted position.
const POPUP_SNAP_QUIET: Duration = Duration::from_millis(25);
/// Hard cap so a popup never stays hidden for long even if an app keeps moving it.
const POPUP_SETTLE_MAX: Duration = Duration::from_millis(120);
/// How far below the title bar a popup opened by a control inside the moved piece may start
/// (in logical pixels). Covers bar-bottom dropdowns, tab hover cards and drop-shadow gaps while
/// excluding popups hanging from a second toolbar row below the bar (such as Steam's Library nav
/// bar or a browser's bookmarks/address bar).
const POPUP_BELOW_BAR_PX: f32 = 12.0;
/// Horizontal/top slack around the unshifted moved piece (in logical pixels) for popups with a
/// small shadow or alignment offset, while excluding unrelated windows of the same PID.
const POPUP_SIDE_SLACK_PX: f32 = 16.0;
/// How many apps' bars are remembered.
const MOST_KNOWN: usize = 48;
/// How soon a bar with something over it is looked at again, and at most how often in a row with
/// nothing new: a palette goes after a while, but what covers the bar may also be there to stay, and
/// each look has the app draw itself once more.
const COVERED_LOOK: Duration = Duration::from_millis(220);
const COVERED_LOOK_LATE: Duration = Duration::from_millis(1500);
const MOST_COVERED_LOOKS: u32 = 30;
/// How long after a click in an app its bar is looked at: soon, once what opened has come in, and once no
/// other click comes.
const CLICK_LOOK_MS: u64 = 100;
const CLICK_LOOK_LATE_MS: u64 = 300;
const CLICKS_LOOK_MS: u64 = 1200;
/// Clicks less than this apart are in a row, and after so many of them its bar is only looked at once
/// they are over.
const CLICKS_IN_A_ROW: Duration = Duration::from_secs(4);
const MOST_CLICK_LOOKS: u8 = 3;
/// How often it is seen whether the user did something, while an app has something in place of its bar.
const WATCH_MS: u64 = 120;
/// How long the bar is followed as it goes or comes back: it may fade.
const A_FADE: Duration = Duration::from_millis(600);
/// The least between two questions about the text cursor of one app.
const CARET_EVERY: Duration = Duration::from_millis(250);

/// What the Dock does for a window, as it has the animations for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleStripAction {
    Minimize(WindowId),
    Close(WindowId),
    /// Maximize it or restore it, whichever it is not: `zoom_now` does it.
    Zoom(WindowId),
    /// A light of it was pressed: what is about to happen may be animated.
    Press(WindowId),
}

/// How the snap preview is tinted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TitleStripLook {
    pub dark: bool,
    pub accent: AccentColor,
}

/// How long the thread of the strips may be held by one thing before it is written down: the pointer
/// over every bar waits for it meanwhile.
const SLOW: Duration = Duration::from_millis(250);

/// Writes down what held the thread of the strips for long, to be looked into.
fn slow(since: Instant, what: impl FnOnce() -> String) {
    let took = since.elapsed();
    if took >= SLOW {
        let what = what();
        crate::probe_dwm_visual::capture_log(&format!(
            "title strips: {what} held the thread for {} ms",
            took.as_millis()
        ));
    }
}

enum Word {
    Apply(WindowButtonsPreferences, TitleStripLook),
    /// And whether the app was busy before it could be looked at; with no look, it still is.
    Looked(isize, Option<(Look, bool)>),
    /// The picture of the window is over it: it may be maximized or restored.
    ZoomNow(isize),
    /// Whether the app's text cursor is in its bar.
    Caret(isize, bool),
    /// What came of something asked through UI Automation.
    Items(Answer),
    Stop,
}

impl Word {
    fn name(&self) -> &'static str {
        match self {
            Self::Apply(..) => "applying the preferences",
            Self::Looked(..) => "a look at a bar",
            Self::ZoomNow(_) => "zooming a window",
            Self::Caret(..) => "the text cursor",
            Self::Items(_) => "what is in a bar",
            Self::Stop => "stopping",
        }
    }
}

/// To the thread of the strips, while there is one.
static STRIPS: Mutex<Option<Line>> = Mutex::new(None);

/// Maximizes a window, or restores it, with its strip out of the way until it is done. Called with
/// the picture of the window over it, or when there is no animation.
pub fn zoom_now(win: WindowId) {
    let raw = win.0 as isize;
    let line = STRIPS.lock().ok().and_then(|line| line.clone());
    match line {
        Some(line) => line.say(Word::ZoomNow(raw)),
        None => pointer::toggle_zoom(window(raw)),
    }
}

/// The window the animations are drawn on, while it shows.
static ANIMATION: AtomicIsize = AtomicIsize::new(0);

/// The animations are drawn over everything on `overlay` from now on, or no more.
pub(crate) fn set_animation_over(overlay: Option<HWND>) {
    let raw = overlay.map_or(0, |overlay| overlay.0 as isize);
    ANIMATION.store(raw, Ordering::Release);
}

fn animation_over() -> HWND {
    window(ANIMATION.load(Ordering::Acquire))
}

/// Sends to the thread of the strips and wakes it.
#[derive(Clone)]
struct Line {
    tx: Sender<Word>,
    thread: u32,
}

impl Line {
    fn say(&self, word: Word) {
        if self.tx.send(word).is_ok() {
            wake(self.thread);
        }
    }
}

fn wake(thread: u32) {
    // SAFETY: A message to our own thread, with nothing in it.
    let _ = unsafe { PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0)) };
}

/// The strips of every window, until dropped.
pub struct TitleStripService {
    line: Line,
    thread: Option<JoinHandle<()>>,
}

impl TitleStripService {
    /// Starts them when the user wants them. What they ask of the Dock goes to `actions`, and
    /// `dock` is woken for it.
    pub fn start(
        preferences: WindowButtonsPreferences,
        look: TitleStripLook,
        actions: Sender<TitleStripAction>,
        dock: DockWakeHandle,
    ) -> Option<Self> {
        if !preferences.on_the_left {
            return None;
        }
        let (tx, rx) = channel();
        let (id_tx, id_rx) = channel();
        let words = tx.clone();
        let thread = std::thread::Builder::new()
            .name("mako-title-strips".into())
            .spawn(move || {
                // SAFETY: Makes the message queue others post to, then tells whose it is.
                let id = unsafe {
                    let mut msg = MSG::default();
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    GetCurrentThreadId()
                };
                let _ = id_tx.send(id);
                let line = Line {
                    tx: words,
                    thread: id,
                };
                Strips::new(preferences, look, line, actions, dock).run(&rx);
            })
            .ok()?;
        let line = Line {
            tx,
            thread: id_rx.recv().ok()?,
        };
        if let Ok(mut strips) = STRIPS.lock() {
            *strips = Some(line.clone());
        }
        Some(Self {
            line,
            thread: Some(thread),
        })
    }

    /// Which apps are left out, or the colours, changed.
    pub fn apply(&self, preferences: WindowButtonsPreferences, look: TitleStripLook) {
        self.line.say(Word::Apply(preferences, look));
    }
}

impl Drop for TitleStripService {
    fn drop(&mut self) {
        if let Ok(mut strips) = STRIPS.lock() {
            *strips = None;
        }
        self.line.say(Word::Stop);
        if let Some(thread) = self.thread.take() {
            join_answering_messages(thread, Instant::now() + Duration::from_secs(2));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Front(HWND),
    Shown(HWND),
    Gone(HWND),
    Renamed(HWND),
    Turned(HWND),
    /// A button was let go over the window, by what let go of the pointer in it.
    Clicked(HWND),
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn heard(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    let event = match event {
        EVENT_SYSTEM_FOREGROUND => Event::Front(hwnd),
        EVENT_OBJECT_SHOW => Event::Shown(hwnd),
        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => Event::Gone(hwnd),
        EVENT_OBJECT_NAMECHANGE => Event::Renamed(hwnd),
        EVENT_SYSTEM_MINIMIZESTART
        | EVENT_SYSTEM_MINIMIZEEND
        | EVENT_OBJECT_CLOAKED
        | EVENT_OBJECT_UNCLOAKED => Event::Turned(hwnd),
        // What had the pointer may be inside the window.
        // SAFETY: Plain read.
        EVENT_SYSTEM_CAPTUREEND => Event::Clicked(unsafe { GetAncestor(hwnd, GA_ROOT) }),
        _ => return,
    };
    EVENTS.with(|events| {
        if let Ok(mut events) = events.try_borrow_mut() {
            events.push(event);
        }
    });
}

/// Wakes a thread after half a millisecond, where the usual waits are as long as a frame.
struct Pace(HANDLE);

impl Pace {
    fn new() -> Option<Self> {
        let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
        // SAFETY: A timer of our own, closed when dropped.
        unsafe { CreateWaitableTimerExW(None, None, flags, TIMER_ALL_ACCESS.0) }.ok().map(Self)
    }

    fn next(&self) -> Option<HANDLE> {
        self.next_after(-5_000)
    }

    fn next_after(&self, due_100ns: i64) -> Option<HANDLE> {
        // SAFETY: Our own timer, and a time read during the call.
        unsafe { SetWaitableTimer(self.0, &raw const due_100ns, 0, None, None, false) }.ok()?;
        Some(self.0)
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        // SAFETY: Our own timer.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What was told of a window: it has another place, its text cursor has, or the user took hold of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Did {
    Move,
    Caret,
    Grab,
}

struct Hooks(Vec<HWINEVENTHOOK>);

impl Hooks {
    fn listen() -> Self {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            (EVENT_SYSTEM_CAPTUREEND, EVENT_SYSTEM_CAPTUREEND),
        ];
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        Self(
            ranges
                .into_iter()
                // SAFETY: Out-of-context hooks, called on this thread and removed on it when
                // dropped.
                .map(|(from, to)| unsafe {
                    SetWinEventHook(from, to, None, Some(heard), 0, 0, flags)
                })
                .filter(|hook| !hook.is_invalid())
                .collect(),
        )
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in &self.0 {
            // SAFETY: Set by this thread.
            let _ = unsafe { UnhookWinEvent(*hook) };
        }
    }
}

/// Something to do for a window later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    Read,
    /// Reads again whatever `Read` found: some apps draw themselves late.
    ReadLate,
    /// Reads once the user left it at that.
    ReadLast,
    /// Sees whether the user did something that may bring back a bar that is gone.
    Watch,
    /// Looks again at which strips are in front: Windows may tell of a new window in front while
    /// the one before still is. For all of them, as the new one may have no strip.
    /// The first time at once: a dialog brings the window under it up a moment after it is told of.
    OrderSoon,
    Order,
    OrderLate,
    Renew,
    /// The app has caught up with the size its window was given.
    Still,
    /// Takes the strip back once a gesture given to the app is over.
    TakeBack,
    Tip,
    /// The blurred band over a bar that is gone is there by now, or went again.
    Band,
    /// Asks where the text cursor of the app is.
    Caret,
    /// Reveals a shifted popup once its app finished repositioning and painting its first frame.
    RevealPopup,
}

/// A popup of another app kept invisible while it settles at its shifted position so the user
/// sees neither the app's snap-back stutter nor its unrendered dark initial frame.
struct CloakedPopup {
    hwnd: HWND,
    strip: HWND,
    style: isize,
    target_x: i32,
    shown_at: Instant,
    reveal_at: Instant,
}

fn popup_reveal_at(shown_at: Instant, now: Instant, snapped: bool) -> Instant {
    let min = shown_at + POPUP_SETTLE_MIN;
    let max = shown_at + POPUP_SETTLE_MAX;
    let want = if snapped { min.max(now + POPUP_SNAP_QUIET) } else { min };
    want.min(max)
}

/// Whether a popup at `rect` sits vertically near the title bar (hanging from or overlapping it,
/// including upward-flipped menus whose bottom still meets the bar), rather than from a lower
/// toolbar or content row.
fn popup_near_bar_y(rect: ScreenRect, frame: ScreenRect, height: i32, scale: f32) -> bool {
    let below = (POPUP_BELOW_BAR_PX * scale).round() as i32;
    let above = (POPUP_SIDE_SLACK_PX * scale).round() as i32;
    rect.y <= frame.y + height + below && rect.bottom() >= frame.y - above
}

/// Whether an unshifted popup at `rect` belongs to a control inside the strip's moved piece
/// `[frame.x, frame.x + cut)` of height `height`.
fn popup_from_moved(
    rect: ScreenRect,
    frame: ScreenRect,
    height: i32,
    cut: i32,
    scale: f32,
) -> bool {
    let side = (POPUP_SIDE_SLACK_PX * scale).round() as i32;
    rect.width > 30
        && rect.height > 20
        && rect.x >= frame.x - side
        && rect.x < frame.x + cut + side
        && popup_near_bar_y(rect, frame, height, scale)
}

/// Whose text cursor is asked for: the window, the one inside of it that has the cursor, and the
/// rows of the screen its bar is on.
struct CaretOf {
    strip: isize,
    inside: isize,
    bar: std::ops::Range<i32>,
}

struct Strips {
    /// The window in front when the strips were last put in order.
    front: HWND,
    preferences: WindowButtonsPreferences,
    look: TitleStripLook,
    line: Line,
    actions: Sender<TitleStripAction>,
    dock: DockWakeHandle,
    strips: Vec<Strip>,
    /// What their blurred bands are made with, once one was needed: `None` in it where Windows has none.
    /// It goes after them.
    frosts: Option<Option<Rc<Frosts>>>,
    due: Vec<(Instant, HWND, Task)>,
    held: Held,
    /// The strip and part the pointer is on.
    over: Option<(HWND, Part)>,
    opened: Opened,
    glow: Option<Surface>,
    lit: Option<(HWND, Item)>,
    /// Apps, and kinds of window of theirs, whose buttons did not go as Windows was to take them.
    draw_their_own: Vec<(AppExe, String)>,
    /// Where what happens to their windows is found, and the one that has the pointer captured.
    sink: Sink,
    captured: Option<HWND>,
    /// The app that was last told where the pointer is, over the piece that moved.
    given: Option<HWND>,
    /// A press on it not passed on yet: it goes with its release, or once it is a drag.
    kept: Option<pointer::Kept>,
    /// The pointer drawn over a tab that is dragged, with the window and how far it is from the
    /// real one.
    ghost: Option<(HWND, i32, ghost::Ghost)>,
    /// A maximized window that is dragged, asked to come off the edge.
    coming_off: Option<pointer::ComingOff>,
    /// What is seen of a window dragged by its bar, with where on it it was taken hold of.
    stand_in: Option<(stand_in::StandIn, POINT)>,
    /// The refreshes the stand-in goes on, of the display the pointer is on.
    vblank: crate::display_clock::Vblank,
    tip: Option<Surface>,
    preview: Option<Surface>,
    displays: Vec<MonitorEntry>,
    history: TileHistory,
    lights: TrafficLightRasterCache,
    known: Vec<Known>,
    /// Apps whose bar is left as it is, with the class of the window.
    alone: Vec<(AppExe, String)>,
    /// Reads apps' title bars off this thread.
    readers: Crew<ReadJob>,
    /// To the thread that asks apps where their text cursor is, once one was asked.
    carets: Option<Sender<CaretOf>>,
    /// To the thread that asks them what is in their bar, and where the last press was.
    asks: Option<Sender<Ask>>,
    /// Popups kept temporarily invisible (`alpha = 0`) while settling at their shifted position.
    cloaked_popups: Vec<CloakedPopup>,
    pressed_at: POINT,
    last_frame: Option<Instant>,
}

impl Drop for Strips {
    fn drop(&mut self) {
        for cloaked in self.cloaked_popups.drain(..) {
            if alive(cloaked.hwnd) {
                stand_in::show_clear(cloaked.hwnd, cloaked.style);
            }
        }
    }
}

impl Strips {
    fn new(
        preferences: WindowButtonsPreferences,
        look: TitleStripLook,
        line: Line,
        actions: Sender<TitleStripAction>,
        dock: DockWakeHandle,
    ) -> Self {
        Self {
            preferences,
            look,
            line,
            actions,
            dock,
            strips: Vec::new(),
            frosts: None,
            due: Vec::new(),
            held: Held::Nothing,
            front: HWND::default(),
            over: None,
            opened: Opened::default(),
            glow: None,
            lit: None,
            draw_their_own: Vec::new(),
            sink: Sink::new(),
            captured: None,
            given: None,
            kept: None,
            ghost: None,
            coming_off: None,
            stand_in: None,
            vblank: Default::default(),
            tip: None,
            preview: None,
            displays: all_monitors_metrics(),
            history: TileHistory::default(),
            lights: TrafficLightRasterCache::new(),
            known: known::load(MOST_KNOWN),
            alone: Vec::new(),
            readers: Crew::new("mako-title-read", read_bar),
            carets: None,
            asks: None,
            cloaked_popups: Vec::new(),
            pressed_at: POINT::default(),
            last_frame: None,
        }
    }

    fn run(mut self, words: &Receiver<Word>) {
        let moved: Arc<Mutex<Vec<(isize, Did)>>> = Arc::default();
        let _moves = {
            let (moved, thread) = (Arc::clone(&moved), self.line.thread);
            WindowMoves::watch(move |what| {
                let what = match what {
                    WindowMove::Moved(hwnd) | WindowMove::DragEnded(hwnd) => {
                        (hwnd.0 as isize, Did::Move)
                    }
                    WindowMove::Caret(hwnd) => (hwnd.0 as isize, Did::Caret),
                    WindowMove::DragStarted(hwnd) => (hwnd.0 as isize, Did::Grab),
                };
                let Ok(mut moved) = moved.lock() else {
                    return;
                };
                // Only the first wakes it: the rest are read together.
                let first = moved.is_empty();
                if !moved.contains(&what) {
                    moved.push(what);
                }
                if first {
                    wake(thread);
                }
            })
        };
        let _hooks = Hooks::listen();
        // It has a frame at most to go after a window that moves, and does next to nothing else.
        // SAFETY: This very thread.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        self.sink.use_here();
        // A window left clear by a drag that never ended, as Mako was gone, is seen again.
        stand_in::bring_back_all();
        self.look_around();

        let pace = Pace::new();
        let anim_due_100ns = -((crate::glass_menu::primary_refresh_period().as_nanos() / 100)
            .clamp(10_000, 166_667) as i64);
        loop {
            let animating = self
                .strips
                .iter()
                .any(|strip| !strip.hidden && strip.anim.is_animating());
            let chased = self.strips.iter().any(Strip::is_dragged);
            let wait = self.wait(pace.is_some(), animating);
            // A window that is dragged is looked for all the time; animating marbles pace off
            // the high-resolution waitable timer (never `DwmFlush` after `UpdateLayeredWindow`).
            let turn = pace.as_ref().and_then(|p| {
                if chased {
                    p.next()
                } else if animating {
                    p.next_after(anim_due_100ns)
                } else {
                    None
                }
            });
            // SAFETY: Waits for messages, and for a timer of ours.
            unsafe {
                let turn = turn.as_ref().map(std::slice::from_ref);
                MsgWaitForMultipleObjectsEx(turn, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            };
            let mut msg = MSG::default();
            // SAFETY: The usual pump of this thread.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                // SAFETY: As above.
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            for word in words.try_iter() {
                let (since, what) = (Instant::now(), word.name());
                if !self.hear(word) {
                    return;
                }
                slow(since, || what.to_string());
            }
            for event in EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut())) {
                let since = Instant::now();
                self.notice(event);
                slow(since, || format!("{event:?}"));
            }
            let went = moved.lock().map(|mut moved| std::mem::take(&mut *moved));
            for (raw, did) in went.unwrap_or_default() {
                let since = Instant::now();
                match did {
                    Did::Move => self.follow(window(raw)),
                    Did::Caret => self.caret_moved(window(raw)),
                    Did::Grab => self.grabbed(window(raw)),
                }
                slow(since, || format!("{did:?} {raw:#x}"));
            }
            for index in 0..self.strips.len() {
                let strip = &self.strips[index];
                if strip.is_dragged() && strip.is_elsewhere() {
                    self.follow(strip.target);
                }
            }
            for seen in surface::coalesced(self.sink.take()) {
                let since = Instant::now();
                match seen {
                    Seen::Pointer(pointer) => self.pointer(pointer),
                    Seen::Look => self.look_changed(),
                }
                slow(since, || format!("{seen:?}"));
            }
            let since = Instant::now();
            self.check_front();
            self.run_due();
            self.animate();
            self.stand_in_frame();
            slow(since, || "tasks due".to_string());
        }
    }

    /// Milliseconds until there is something to do: forever when there is nothing.
    fn wait(&self, has_pace: bool, animating: bool) -> u32 {
        // A window seen by its stand-in goes on at every frame, which `stand_in_frame` waits for.
        if self.stand_in.is_some() {
            return 0;
        }
        if animating && !has_pace {
            return 8;
        }
        // Less than a frame, for as long as a window is dragged and a moment after.
        let most = if self.strips.iter().any(Strip::is_dragged) { 3 } else { u32::MAX };
        let now = Instant::now();
        self.due
            .iter()
            .map(|(at, ..)| at.saturating_duration_since(now).as_millis() as u32 + 1)
            .min()
            .unwrap_or(u32::MAX)
            .min(most)
    }

    fn later(&mut self, hwnd: HWND, task: Task, after_ms: u64) {
        self.due
            .retain(|(_, other, what)| *other != hwnd || *what != task);
        let at = Instant::now() + Duration::from_millis(after_ms);
        self.due.push((at, hwnd, task));
    }

    fn index(&self, hwnd: HWND) -> Option<usize> {
        self.strips.iter().position(|strip| strip.target == hwnd)
    }

    // ---- Which windows ------------------------------------------------------------------

    /// The windows that are there already. What they show is what they look like, however little it
    /// is: nobody opened them just now.
    fn look_around(&mut self) {
        for hwnd in top_level_windows() {
            let before = self.strips.len();
            self.consider(hwnd);
            for strip in &mut self.strips[before..] {
                strip.draws_late = is_away(hwnd);
            }
            // Mako was cut short before, and the marbles are not for this window any more.
            if self.index(hwnd).is_none() {
                bare::dress(hwnd);
            }
        }
    }

    fn consider(&mut self, hwnd: HWND) {
        if self.index(hwnd).is_some()
            || is_own_window(hwnd)
            || !is_app_window(hwnd)
            || is_cloaked(hwnd)
        {
            return;
        }
        if !app_of(hwnd).is_some_and(|app| wants(&self.preferences, app)) {
            return;
        }
        if let Some(strip) = Strip::new(hwnd, window_pid(hwnd), &self.sink) {
            self.strips.push(strip);
            let index = self.strips.len() - 1;
            self.show_as_known(index);
            self.strips[index].stir(NEW_WINDOW);
            self.read(index);
        }
    }

    /// The same for a window that was not yet like the last one when it came.
    fn show_if_known(&mut self, index: usize) {
        let strip = &mut self.strips[index];
        if strip.shown.is_none() && !strip.settled() {
            if let Some(frame) = frame_rect(strip.target) {
                strip.frame = frame;
            }
            self.show_as_known(index);
        }
    }

    /// Puts the lights on a new window as they were on the last one of its app: it has them from
    /// its first moment, and what is read of it meanwhile sets them right.
    fn show_as_known(&mut self, index: usize) {
        let strip = &self.strips[index];
        let hwnd = strip.target;
        let (app, class, style) = (app_of(hwnd), class_name(hwnd), boxes_of(hwnd));
        let known = self.known.iter().find(|known| {
            Some(known.app) == app
                && known.class == class
                && known.style == style
                && (known.scale - strip.scale).abs() < 0.01
                && known.reading.suits(strip.frame.width, strip.shift)
        });
        let Some(known) = known else {
            return;
        };
        let probe = Probe {
            frame: strip.frame,
            reading: known.reading.clone(),
            standard: known.standard,
            told: false,
            grips: Vec::new(),
            menu: known.menu,
            pressed: paint::Pressed::default(),
            bare: bare::is(strip.target),
            stays_dressed: false,
            answers: probe::Answers::default(),
        };
        let looks = known.looks.clone();
        let strip = &mut self.strips[index];
        strip.looks = looks;
        strip.adopt(probe);
        strip.guessed = true;
        strip.show_kept_look();
        strip.stack(true);
    }

    fn leave_alone(&mut self, index: usize) {
        if !self.is_left_alone(index)
            && let Some(app) = app_of(self.strips[index].target)
        {
            self.alone.push((app, class_name(self.strips[index].target)));
        }
    }

    /// Whether the bar of the last window like this one was the app's own to keep.
    fn is_left_alone(&self, index: usize) -> bool {
        let hwnd = self.strips[index].target;
        let (app, class) = (app_of(hwnd), class_name(hwnd));
        self.alone.iter().any(|(of, name)| Some(*of) == app && *name == class)
    }

    fn remember(&mut self, index: usize) {
        let strip = &self.strips[index];
        let (Some(shown), Some(app)) = (&strip.shown, app_of(strip.target)) else {
            return;
        };
        // It told before what it no longer does.
        if strip.has_told && !shown.told {
            return;
        }
        let known = Known {
            app,
            class: class_name(strip.target),
            scale: strip.scale,
            style: boxes_of(strip.target),
            reading: shown.reading.clone(),
            standard: shown.standard,
            menu: shown.menu,
            looks: strip.looks.clone(),
        };
        self.alone
            .retain(|(app, class)| (*app, class) != (known.app, &known.class));
        let last = self.known.iter().position(|other| other.is_of(&known));
        let last = last.map(|at| self.known.remove(at));
        let news = known.is_news(last.as_ref());
        self.known.insert(0, known);
        self.known.truncate(MOST_KNOWN);
        if news {
            known::save(&self.known);
        }
    }

    fn forget(&mut self, hwnd: HWND) {
        self.unlight(hwnd);
        if let Some(index) = self.index(hwnd) {
            self.strips.remove(index);
            self.history.forget(id_of(hwnd));
        }
        self.due.retain(|(_, other, _)| *other != hwnd);
        if self.over.is_some_and(|(of, _)| of == hwnd) {
            self.over = None;
        }
        self.kept.take_if(|kept| kept.hwnd == hwnd);
        if self.ghost.as_ref().is_some_and(|(of, ..)| *of == hwnd) {
            self.let_the_pointer_be();
        }
        let mut i = 0;
        while i < self.cloaked_popups.len() {
            if self.cloaked_popups[i].strip == hwnd || self.cloaked_popups[i].hwnd == hwnd {
                let cloaked = self.cloaked_popups.swap_remove(i);
                if alive(cloaked.hwnd) {
                    stand_in::show_clear(cloaked.hwnd, cloaked.style);
                }
                self.due.retain(|(_, other, task)| {
                    !(*other == cloaked.hwnd && *task == Task::RevealPopup)
                });
            } else {
                i += 1;
            }
        }
    }

    /// `false` when it is to stop.
    fn hear(&mut self, word: Word) -> bool {
        match word {
            Word::Stop => return false,
            Word::Apply(preferences, look) => {
                self.look = look;
                if preferences != self.preferences {
                    self.preferences = preferences;
                    let out: Vec<HWND> = self
                        .strips
                        .iter()
                        .map(|strip| strip.target)
                        .filter(|hwnd| app_of(*hwnd).is_none_or(|app| !wants(&preferences, app)))
                        .collect();
                    for hwnd in out {
                        self.forget(hwnd);
                    }
                    self.look_around();
                }
            }
            Word::Looked(raw, Some((look, busy))) => {
                if let Some(index) = self.index(window(raw)).filter(|_| busy) {
                    // It is only starting: what it shows now may not be all of it.
                    let strip = &mut self.strips[index];
                    strip.tries = 0;
                    strip.draws_late = true;
                    strip.stir(if strip.shown.is_some() { A_CHANGE } else { NEW_WINDOW });
                }
                self.looked(window(raw), look);
            }
            Word::Looked(raw, None) => {
                if !alive(window(raw)) {
                    // Nothing told that it went.
                    self.forget(window(raw));
                } else if let Some(index) = self.index(window(raw)) {
                    self.strips[index].reading = false;
                }
            }
            Word::ZoomNow(raw) => {
                // It is there again as soon as the window has its new place, under the picture;
                // until then it would be left where the window no longer is.
                if let Some(index) = self.index(window(raw)) {
                    self.strips[index].step_out();
                    self.later(window(raw), Task::TakeBack, 500);
                }
                pointer::toggle_zoom(window(raw));
            }
            Word::Caret(raw, in_bar) => {
                if let Some(index) = self.index(window(raw)) {
                    let strip = &mut self.strips[index];
                    let was = std::mem::replace(&mut strip.typing_in_bar, in_bar);
                    if was != in_bar || strip.over.is_some() {
                        self.read(index);
                        // What opens or closes may take a moment to.
                        self.later(window(raw), Task::Read, 140);
                    }
                }
            }
            Word::Items(Answer::Listed(raw, items)) => {
                if let Some(index) = self.index(window(raw)) {
                    self.strips[index].listing = false;
                    self.strips[index].tabs = items::count_tabs(&items);
                    self.strips[index].items = Some(items);
                }
            }
            Word::Items(Answer::Pressed(raw, done)) => {
                if !done {
                    self.give_click(window(raw), self.pressed_at, false);
                }
                self.look_again(window(raw));
            }
        }
        true
    }

    // ---- Reading the bar ----------------------------------------------------------------

    /// Looks at a bar in which something happened. Every look holds up the app for a frame or two, so
    /// one with tabs, all of which is shown as the app draws it, is looked at once that is over.
    fn look_after(&mut self, index: usize, ms: u64) {
        let strip = &self.strips[index];
        let tabs = strip.shown.as_ref().is_some_and(|shown| shown.reading.tabs);
        let ms = if tabs {
            TABS_SETTLE_MS
        } else if strip.catches() {
            ms.max(CATCHES_SETTLE_MS)
        } else {
            ms
        };
        self.later(strip.target, Task::Read, ms);
    }

    /// After something that may have changed the bar.
    fn look_again(&mut self, hwnd: HWND) {
        // What was pressed may have moved everything in the bar.
        self.unlight(hwnd);
        if let Some(index) = self.index(hwnd) {
            self.strips[index].items = None;
            self.strips[index].stir(A_CHANGE);
            self.look_after(index, 40);
            self.later(hwnd, Task::Renew, 650);
        }
    }

    fn read(&mut self, index: usize) {
        let strip = &mut self.strips[index];
        let away = is_away(strip.target);
        if strip.reading || strip.aside != Aside::No || strip.menu.is_some() || away {
            return;
        }
        // Every look is a hundred questions and a picture, while the app has all it can do to keep
        // up with the edge that is dragged. One that only starts is looked at once it is done.
        let stood_in = strip.stood_in.is_some();
        let settling_popup = self.cloaked_popups.iter().any(|p| p.strip == strip.target);
        if (strip.is_dragged() || strip.is_lifted() || stood_in || settling_popup)
            && strip.shown.is_some()
        {
            let hwnd = strip.target;
            return self.later(hwnd, Task::Read, if settling_popup { 120 } else { 60 });
        }
        strip.reading = true;
        strip.looked_at = Instant::now();
        let (raw, shift, scale) = (strip.target.0 as isize, strip.shift, strip.scale);
        let shown = strip.shown.as_ref().map(|shown| Shown {
            reading: shown.reading.clone(),
            guessed: strip.guessed,
            exact: !strip.guessed && shown.told && !shown.standard,
            answers: strip.answers,
        });
        let undress = !app_of(strip.target)
            .is_some_and(|app| self.draw_their_own.contains(&(app, class_name(strip.target))));
        let line = self.line.clone();
        let job = ReadJob {
            raw,
            shift,
            scale,
            shown,
            undress,
            line,
        };
        if !self.readers.put(job, |waiting| waiting.raw == raw) {
            self.strips[index].reading = false;
        }
    }

    /// What a look came to, and when the next one is: one that comes after what was drawn late
    /// is the one that counts.
    fn looked(&mut self, hwnd: HWND, look: Look) {
        let own = matches!(look, Look::Own);
        self.take_look(hwnd, look);
        if let Some(index) = self.index(hwnd) {
            if self.strips[index].is_gone() {
                self.later(hwnd, Task::Watch, WATCH_MS);
            }
            let frosts = &mut self.frosts;
            let made = || frosts.get_or_insert_with(|| Frosts::new().ok()).clone();
            if let Some(wait) = self.strips[index].band_over(made) {
                self.later(hwnd, Task::Band, wait.as_millis() as u64);
            }
        }
        if let Some(index) = self.index(hwnd).filter(|_| !own)
            && let Some(wait) = self.strips[index].next_look()
        {
            let wait = wait.as_millis() as u64;
            // A second look at something new comes sooner.
            let soon = self.due.iter().any(|(at, other, task)| {
                *other == hwnd
                    && *task == Task::Read
                    && *at <= Instant::now() + Duration::from_millis(wait)
            });
            if !soon {
                self.later(hwnd, Task::Read, wait);
            }
        }
    }

    fn take_look(&mut self, hwnd: HWND, look: Look) {
        let Some(index) = self.index(hwnd) else {
            return;
        };
        let strip = &mut self.strips[index];
        strip.reading = false;
        // An app may bring its window up late, with nothing to tell of it, or put one of its own
        // over ours inside of it.
        strip.stack(false);
        strip.keep_catching();
        strip.tries = strip.tries.saturating_add(1);
        let tries = strip.tries;
        if !matches!(look, Look::Covered(..)) {
            strip.covered_looks = 0;
        }
        if !matches!(look, Look::NoRoom) {
            strip.no_room = 0;
        }
        let probe = match look {
            Look::Bar(probe) => Some(*probe),
            Look::Nothing => None,
            Look::Own => {
                self.leave_alone(index);
                let strip = &mut self.strips[index];
                strip.pending = None;
                strip.shown = None;
                strip.over = None;
                strip.hide();
                return;
            }
            Look::NoRoom => {
                strip.no_room = strip.no_room.saturating_add(1);
                // Once may be a page on its way, under a bar that has room once it is there.
                if strip.shown.is_some() && strip.no_room < 2 {
                    self.later(hwnd, Task::Read, 120);
                    return;
                }
                // Twice is the bar as it is, as one shown from a look before the app had drawn it
                // all: it goes now, not after some looks that come to nothing, as those of a window
                // that is only starting are not counted, and it would stay as it was for good.
                strip.pending = None;
                strip.over = None;
                if strip.shown.take().is_some() {
                    strip.hide();
                    // The page may be one more on its way, with room once it is there.
                    strip.stir(A_CHANGE);
                }
                return;
            }
            Look::Covered(from, ink) => {
                // It may have been on its way there, or goes again. Once it is left at that, the
                // text cursor tells of it, the name of the window or the window itself.
                let news = strip.make_way(from, ink);
                strip.covered_looks = if news { 0 } else { strip.covered_looks.saturating_add(1) };
                if let Some(wait) = look_under_cover(strip.covered_looks) {
                    self.later(hwnd, Task::ReadLate, wait.as_millis() as u64);
                }
                return;
            }
        };
        let Some(probe) = probe else {
            // Nothing to see yet, or its buttons went away for good.
            strip.pending = None;
            if tries >= 4 && strip.shown.take().is_some() {
                strip.hide();
            }
            if tries < 7 {
                let tries = u64::from(tries);
                self.later(hwnd, Task::Read, 120 * tries * tries);
            } else {
                strip.tries = 0;
            }
            return;
        };
        // The last one of this app had its own after all, once it was drawn: no lights that go again.
        if strip.shown.is_none() && !strip.settled() && self.is_left_alone(index) {
            return;
        }
        let strip = &mut self.strips[index];
        strip.answers = probe.answers;
        if probe.stays_dressed
            && let Some(app) = app_of(strip.target)
        {
            self.draw_their_own.push((app, class_name(strip.target)));
        }
        let late = strip.draws_late && !strip.settled();
        let (shown, pending) = (strip.shown.as_ref(), strip.pending.as_ref());
        match verdict(&probe, shown, pending, late, &mut strip.tries) {
            Verdict::NotDrawn => strip.pending = None,
            Verdict::Same => {
                let was = strip.shown.as_ref().is_some_and(|shown| shown.standard);
                let other_bar = was != probe.standard;
                let gone = strip.is_gone();
                strip.refresh(probe);
                if gone != strip.is_gone() {
                    strip.clicks = 0;
                    strip.stir(A_FADE);
                }
                strip.keep_look();
                strip.keep_reflected();
                if strip.settled() {
                    self.remember(index);
                }
                if other_bar {
                    self.later(hwnd, Task::Renew, 260);
                }
            }
            Verdict::Show => {
                strip.adopt(probe);
                strip.stack(true);
                self.unlight(hwnd);
                self.later(hwnd, Task::Renew, 260);
            }
            Verdict::LookAgain => {
                strip.pending = Some(probe);
                self.later(hwnd, Task::Read, 50);
            }
            Verdict::GiveUp => strip.pending = Some(probe),
        }
    }

    /// While an app has something in place of its bar, as a picture, a key may close that and nothing
    /// tells of it. So once the user did something the bar is looked at, and with nothing done it is
    /// not: the app is not to draw itself for as long as it is there.
    fn watch(&mut self, index: usize) {
        let strip = &self.strips[index];
        // Behind others it is looked at as it comes to the front, and goes on from there.
        if strip.hidden || !strip.is_gone() || !(strip.in_front() || cfg!(test)) {
            return;
        }
        let hwnd = strip.target;
        if look_after_input(since_input(), strip.looked_at.elapsed()) {
            self.read(index);
        }
        self.later(hwnd, Task::Watch, WATCH_MS);
    }

    /// The text cursor of an app moved: it may be in something that just opened over the bar, or
    /// have left it. Only the place of the cursor is asked for, and not for every letter typed.
    fn caret_moved(&mut self, inside: HWND) {
        // SAFETY: Plain read.
        let hwnd = unsafe { GetAncestor(inside, GA_ROOT) };
        let Some(index) = self.index(hwnd) else {
            return;
        };
        let strip = &mut self.strips[index];
        if strip.hidden || strip.shown.as_ref().is_none_or(|shown| shown.standard) {
            return;
        }
        let last = strip.caret.map(|(_, at)| at);
        if last.is_none_or(|last| last.elapsed() >= CARET_EVERY) {
            strip.caret = Some((inside, Instant::now()));
            self.ask_caret(index);
        } else {
            strip.caret = last.map(|last| (inside, last));
            self.later(hwnd, Task::Caret, CARET_EVERY.as_millis() as u64);
        }
    }

    fn ask_caret(&mut self, index: usize) {
        let strip = &mut self.strips[index];
        let (Some((inside, _)), Some((height, _))) = (strip.caret, strip.bar()) else {
            return;
        };
        strip.caret = Some((inside, Instant::now()));
        let of = CaretOf {
            strip: strip.target.0 as isize,
            inside: inside.0 as isize,
            bar: strip.frame.y..strip.frame.y + height,
        };
        // One thread for all of them: it is asked as someone types, and starting each time would
        // cost far more than the question. It ends with the strips.
        let line = &self.line;
        let carets = self.carets.get_or_insert_with(|| {
            let (tx, rx) = channel::<CaretOf>();
            let line = line.clone();
            let _ = std::thread::Builder::new()
                .name("mako-title-caret".into())
                .spawn(move || {
                    let com = Com::start();
                    for of in rx {
                        let top = caret_top(window(of.inside), &com);
                        let in_bar = top.is_some_and(|y| of.bar.contains(&y));
                        line.say(Word::Caret(of.strip, in_bar));
                    }
                });
            tx
        });
        let _ = carets.send(of);
    }

    fn look_changed(&mut self) {
        self.displays = all_monitors_metrics();
        let windows: Vec<HWND> = self.strips.iter().map(|strip| strip.target).collect();
        for hwnd in windows {
            self.later(hwnd, Task::Read, 200);
            self.later(hwnd, Task::ReadLate, 1500);
        }
    }

    // ---- Following the windows ----------------------------------------------------------

    fn notice(&mut self, event: Event) {
        if matches!(event, Event::Front(_) | Event::Shown(_))
            && crate::trial::aside(crate::trial::Part::Marbles)
        {
            return;
        }
        match event {
            Event::Front(hwnd) => {
                self.consider(hwnd);
                self.in_order();
                self.later(HWND::default(), Task::OrderSoon, 25);
                self.later(HWND::default(), Task::Order, 200);
                self.later(HWND::default(), Task::OrderLate, 1000);
            }
            Event::Shown(hwnd) => {
                if self.index(hwnd).is_some() {
                    self.turned(hwnd);
                } else {
                    self.menu_came(hwnd);
                    self.popup(hwnd);
                    self.go_under(hwnd);
                    self.consider(hwnd);
                }
            }
            Event::Gone(hwnd) => {
                self.opened.placed.retain(|(other, _)| *other != hwnd);
                self.uncloak_popup(hwnd);
                if !alive(hwnd) {
                    self.forget(hwnd);
                } else if self.index(hwnd).is_some() {
                    self.turned(hwnd);
                }
            }
            Event::Renamed(hwnd) => {
                if let Some(index) = self.index(hwnd) {
                    let strip = &mut self.strips[index];
                    strip.items = None;
                    // A tab may have come or gone. A title that counts seconds is no such thing.
                    if strip.stirred.elapsed() > A_CHANGE * 2 {
                        strip.stir(A_CHANGE);
                        self.look_after(index, 40);
                    } else {
                        self.look_after(index, 250);
                    }
                }
            }
            Event::Turned(hwnd) => {
                self.consider(hwnd);
                self.turned(hwnd);
            }
            Event::Clicked(hwnd) => {
                // What was clicked in the window may have opened a page, drawn by a window of the
                // app's that is new, and over ours.
                if let Some(index) = self.index(hwnd) {
                    let strip = &mut self.strips[index];
                    strip.keep_catching();
                    // The page may have another header, in a window that keeps its name.
                    let last = strip.clicked.replace(Instant::now());
                    let in_a_row = last.is_some_and(|last| last.elapsed() < CLICKS_IN_A_ROW);
                    strip.clicks = if in_a_row { strip.clicks.saturating_add(1) } else { 0 };
                    let catches = strip.catches();
                    match looks_after_click(strip.shown.as_ref(), strip.clicks) {
                        Looks::None => {}
                        Looks::Soon => {
                            self.look_after(index, CLICK_LOOK_MS);
                            if !catches {
                                self.later(hwnd, Task::ReadLate, CLICK_LOOK_LATE_MS);
                            }
                            self.later(hwnd, Task::ReadLast, CLICKS_LOOK_MS);
                        }
                        Looks::Last => self.later(hwnd, Task::ReadLast, CLICKS_LOOK_MS),
                    }
                }
            }
        }
    }

    /// Every strip goes where its window is, in front or behind, and looks like it.
    fn in_order(&mut self) {
        // SAFETY: Plain read.
        self.front = unsafe { GetForegroundWindow() };
        let mut turned = Vec::new();
        for strip in &mut self.strips {
            let front = strip.in_front();
            if !strip.hidden {
                strip.keep_catching();
            }
            if strip.chrome.on_focus_changed(front) {
                let back_changed = strip.back();
                if !strip.hidden {
                    if back_changed {
                        strip.place();
                        strip.reflect(false);
                    }
                    strip.show_kept_look();
                    strip.retarget();
                    turned.push(strip.target);
                }
            }
            if !strip.hidden {
                strip.keep_reflected();
                strip.stack(false);
            }
            if strip.is_bare() && bare::came_back(strip.target) {
                turned.push(strip.target);
            }
        }
        // A bar has other colours in front and behind, and some fade from one to the other.
        for hwnd in turned {
            self.later(hwnd, Task::Read, 100);
            self.later(hwnd, Task::ReadLate, 450);
        }
    }

    /// Another window is in front, and nothing told of it.
    fn check_front(&mut self) {
        // SAFETY: Plain read.
        let front = unsafe { GetForegroundWindow() };
        if front != self.front && !front.is_invalid() && !is_own_window(front) {
            self.notice(Event::Front(front));
        }
    }

    /// The window was minimized, hidden, shown or restored.
    fn turned(&mut self, hwnd: HWND) {
        let Some(index) = self.index(hwnd) else {
            return;
        };
        self.show_if_known(index);
        let strip = &mut self.strips[index];
        // Back on the screen, an app may take long to draw itself.
        strip.draws_late = true;
        strip.stir(if strip.shown.is_some() { A_CHANGE } else { NEW_WINDOW });
        if strip.place() {
            self.came_back(index);
        }
        if self.strips[index].hidden {
            self.unlight(hwnd);
        }
        self.later(hwnd, Task::Read, 80);
    }

    fn came_back(&mut self, index: usize) {
        let strip = &mut self.strips[index];
        strip.stack(true);
        strip.reflect(true);
        let hwnd = strip.target;
        self.later(hwnd, Task::Renew, 260);
        self.later(hwnd, Task::ReadLate, 700);
    }

    /// The user took hold of a window, which did not move yet.
    fn grabbed(&mut self, hwnd: HWND) {
        // A tab dragged out of the app is a window of its own, which goes with the real pointer.
        self.let_the_pointer_be();
        if let Some(index) = self.index(hwnd) {
            self.strips[index].lift();
            self.later(hwnd, Task::Still, 400);
        }
    }

    fn follow(&mut self, hwnd: HWND) {
        let Some(index) = self.index(hwnd) else {
            self.popup(hwnd);
            return;
        };
        // Nor while it is seen by what stands in for it: its own window is still on its way there.
        let stood_in = self.strips[index].stood_in.is_some();
        if stood_in || matches!(self.held, Held::Window { strip, .. } if strip == hwnd) {
            return;
        }
        self.show_if_known(index);
        let strip = &mut self.strips[index];
        let before = strip.frame;
        let back = strip.place();
        strip.keep_reflected();
        if strip.is_dragged() && !back {
            // Only its place counts until it rests. Then the rest of this comes, once.
            strip.lift();
            if strip.corners_changed() {
                strip.repaint();
                strip.place();
            }
            if strip.frame != before {
                let caught_up = strip::CATCHES_UP.as_millis() as u64 + 20;
                self.later(hwnd, Task::Still, caught_up);
                self.unlight(hwnd);
            }
            return;
        }
        if strip.rescale() || strip.is_bare() && bare::came_back(hwnd) {
            self.later(hwnd, Task::Read, 40);
            return;
        }
        if strip.corners_changed() {
            strip.repaint();
        }
        if back {
            self.came_back(index);
        } else {
            strip.stack(false);
        }
        let now = self.strips[index].frame;
        if before != now {
            self.unlight(hwnd);
        }
        if (before.width, before.height) != (now.width, now.height) {
            let caught_up = strip::CATCHES_UP.as_millis() as u64 + 20;
            self.later(hwnd, Task::Still, caught_up);
            self.later(hwnd, Task::Read, 40);
            self.later(hwnd, Task::ReadLate, 900);
        } else if (before.x, before.y) != (now.x, now.y) {
            // The desktop seen through its bar is another one there.
            self.later(hwnd, Task::ReadLate, 200);
        }
    }

    /// A bubble or a small window the app put over its own bar stays over the strip too.
    fn go_under(&self, hwnd: HWND) {
        let Some(rect) = window_rect(hwnd).filter(|rect| rect.width > 30 && rect.height > 20) else {
            return;
        };
        let pid = window_pid(hwnd);
        let over = |strip: &&Strip| {
            strip.pid == pid
                && !strip.hidden
                && strip.bar().is_some_and(|(height, _)| {
                    let frame = strip.frame;
                    rect.x < frame.right()
                        && rect.right() > frame.x
                        && rect.y < frame.y + height
                        && rect.bottom() > frame.y
                })
        };
        // SAFETY: Plain reads.
        let owner = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
        for strip in self.strips.iter().filter(over) {
            if owner == strip.target && hwnd != strip.target {
                strip.go_under(hwnd);
            }
        }
    }

    /// A menu the app opened for a press on the moved piece: it opens where that was, so it is
    /// put under what was pressed, as often as the app puts it back.
    fn popup(&mut self, hwnd: HWND) {
        let recent = self.opened.at.is_some_and(|at| at.elapsed() < MENU_AFTER);
        let strip = self.opened.strip.filter(|_| recent);
        let Some(index) = strip.and_then(|of| self.index(of)) else {
            return;
        };
        let strip = &self.strips[index];
        // With the bar back where the app has it, so is what opens from it.
        if strip.menu.is_some() {
            return;
        }
        // SAFETY: Plain reads.
        let shown = unsafe {
            IsWindowVisible(hwnd).as_bool()
                && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD.0 == 0
        };
        let (Some(rect), Some((height, cut))) = (window_rect(hwnd), strip.bar()) else {
            return;
        };
        if !shown || window_pid(hwnd) != strip.pid {
            return;
        }
        let frame = strip.frame;
        let scale = strip.scale;
        let strip_target = strip.target;
        let strip_shift = strip.shift;
        let embedded = strip.keeps_hover_with_button();
        let known = self.opened.placed.iter().position(|(other, _)| *other == hwnd);
        // Already at our shifted X and still anchored to the title bar: nothing to do.
        if known.is_some_and(|n| self.opened.placed[n].1 == rect.x)
            && popup_near_bar_y(rect, frame, height, scale)
        {
            return;
        }
        if !popup_from_moved(rect, frame, height, cut, scale) {
            // If the app reused a previously shifted popup HWND for a menu outside the title bar
            // (e.g. a second-row nav bar below it), stop tracking and reveal it where the app put it.
            if let Some(n) = known {
                self.opened.placed.swap_remove(n);
            }
            self.uncloak_popup(hwnd);
            return;
        }
        if known.is_none() && self.opened.placed.len() > 6 {
            return;
        }
        let x = rect.x + strip_shift;
        match known {
            Some(n) => self.opened.placed[n].1 = x,
            None => self.opened.placed.push((hwnd, x)),
        }
        let now = Instant::now();
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        if let Some(cloaked) = self.cloaked_popups.iter_mut().find(|p| p.hwnd == hwnd) {
            // The app snapped its popup back to its unshifted x while cloaked: move it back
            // unseen and give it a brief quiet window before reveal.
            // SAFETY: A menu that is up for a moment; only its place changes.
            let _ = unsafe { SetWindowPos(hwnd, None, x, rect.y, 0, 0, flags) };
            cloaked.target_x = x;
            cloaked.reveal_at = popup_reveal_at(cloaked.shown_at, now, true);
            let wait = cloaked.reveal_at.saturating_duration_since(now).as_millis() as u64;
            self.later(hwnd, Task::RevealPopup, wait.max(1));
            return;
        }
        let should_cloak = embedded || known.is_some();
        if should_cloak
            && let Some(style) = stand_in::hide_clear(hwnd)
        {
            // SAFETY: A menu that is up for a moment; only its place changes.
            let _ = unsafe { SetWindowPos(hwnd, None, x, rect.y, 0, 0, flags) };
            let reveal_at = popup_reveal_at(now, now, known.is_some());
            self.cloaked_popups.push(CloakedPopup {
                hwnd,
                strip: strip_target,
                style,
                target_x: x,
                shown_at: now,
                reveal_at,
            });
            let wait = reveal_at.saturating_duration_since(now).as_millis() as u64;
            self.later(hwnd, Task::RevealPopup, wait.max(1));
            return;
        }
        // SAFETY: A menu that is up for a moment; only its place changes.
        let _ = unsafe { SetWindowPos(hwnd, None, x, rect.y, 0, 0, flags) };
        let moved = ScreenRect::new(x, rect.y, rect.width, rect.height);
        if self.strips[index].overlaps_bar_rect(moved) {
            self.strips[index].go_under(hwnd);
        }
    }

    /// Restores a cloaked popup immediately when it hides/closes before its settle timer fires.
    fn uncloak_popup(&mut self, hwnd: HWND) {
        let Some(pos) = self.cloaked_popups.iter().position(|p| p.hwnd == hwnd) else {
            return;
        };
        let cloaked = self.cloaked_popups.swap_remove(pos);
        self.due
            .retain(|(_, other, task)| !(*other == hwnd && *task == Task::RevealPopup));
        if alive(hwnd) {
            stand_in::show_clear(hwnd, cloaked.style);
        }
    }

    /// Reveals a cloaked popup once it has settled at `target_x` and painted its first frame.
    fn reveal_popup(&mut self, hwnd: HWND) {
        let Some(pos) = self.cloaked_popups.iter().position(|p| p.hwnd == hwnd) else {
            return;
        };
        let now = Instant::now();
        // SAFETY: Plain read.
        let visible = alive(hwnd) && unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !visible {
            let cloaked = self.cloaked_popups.swap_remove(pos);
            if alive(hwnd) {
                stand_in::show_clear(hwnd, cloaked.style);
            }
            return;
        }
        let target_x = self.cloaked_popups[pos].target_x;
        let shown_at = self.cloaked_popups[pos].shown_at;
        let strip_hwnd = self.cloaked_popups[pos].strip;
        let mut final_rect = window_rect(hwnd);
        let still_from_bar = self.index(strip_hwnd).zip(final_rect).is_some_and(|(idx, rect)| {
            let strip = &self.strips[idx];
            strip.bar().is_some_and(|(height, _)| {
                popup_near_bar_y(rect, strip.frame, height, strip.scale)
            })
        });
        if !still_from_bar {
            self.opened.placed.retain(|(other, _)| *other != hwnd);
        } else if let Some(rect) = final_rect
            && rect.x != target_x
        {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: Keep the popup aligned under its shifted menu item before revealing it.
            let _ = unsafe { SetWindowPos(hwnd, None, target_x, rect.y, 0, 0, flags) };
            if now < shown_at + POPUP_SETTLE_MAX {
                let reveal_at = popup_reveal_at(shown_at, now, true);
                self.cloaked_popups[pos].reveal_at = reveal_at;
                let wait = reveal_at.saturating_duration_since(now).as_millis() as u64;
                self.later(hwnd, Task::RevealPopup, wait.max(1));
                return;
            }
            // SAFETY: Ensure the final move lands before removing alpha=0.
            let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
            final_rect = Some(ScreenRect::new(target_x, rect.y, rect.width, rect.height));
        }
        let cloaked = self.cloaked_popups.swap_remove(pos);
        stand_in::show_clear(hwnd, cloaked.style);
        if let (Some(index), Some(rect)) = (self.index(cloaked.strip), final_rect)
            && self.strips[index].overlaps_bar_rect(rect)
        {
            self.strips[index].go_under(hwnd);
        }
    }

    fn run_due(&mut self) {
        let now = Instant::now();
        let (ready, rest): (Vec<_>, Vec<_>) = self.due.drain(..).partition(|(at, ..)| *at <= now);
        self.due = rest;
        for (_, hwnd, task) in ready {
            let since = Instant::now();
            self.do_task(hwnd, task);
            slow(since, || format!("{task:?} {:#x}", hwnd.0 as isize));
        }
    }

    fn do_task(&mut self, hwnd: HWND, task: Task) {
        if matches!(task, Task::OrderSoon | Task::Order | Task::OrderLate) {
            return self.in_order();
        }
        if task == Task::RevealPopup {
            return self.reveal_popup(hwnd);
        }
        let Some(index) = self.index(hwnd) else {
            return;
        };
        match task {
            Task::Read | Task::ReadLate | Task::ReadLast => self.read(index),
            Task::Watch => self.watch(index),
            Task::Band => self.strips[index].band_done(),
            Task::OrderSoon | Task::Order | Task::OrderLate => {}
            Task::Renew => self.strips[index].reflect(true),
            Task::Still => {
                let held = matches!(self.held, Held::Window { strip, .. } if strip == hwnd);
                let held = held || self.strips[index].stood_in.is_some();
                if held || !self.strips[index].came_to_rest() {
                    return self.later(hwnd, Task::Still, 120);
                }
                self.follow(hwnd);
                // By then nothing of ours is inside of it.
                self.later(hwnd, Task::Read, 80);
                self.later(hwnd, Task::ReadLate, 600);
            }
            Task::TakeBack => self.take_back(hwnd),
            Task::Tip => self.show_tip(),
            Task::Caret => self.ask_caret(index),
            Task::RevealPopup => {}
        }
    }

    fn animate(&mut self) {
        let now = Instant::now();
        let dt = self
            .last_frame
            .map_or(1.0 / 60.0, |last| (now - last).as_secs_f32());
        let mut moving = false;
        for strip in &mut self.strips {
            if strip.hidden || !strip.anim.is_animating() {
                continue;
            }
            moving |= strip.anim.step(dt);
            strip.paint_lights(&mut self.lights);
        }
        self.last_frame = moving.then_some(now);
    }
}

/// What is done with a bar that was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The app has not drawn it yet: what is known of it stays.
    NotDrawn,
    /// It has the shape of what is shown: only its colours may be others.
    Same,
    Show,
    /// It is believed once the next look says the same.
    LookAgain,
    /// No two looks agree: it waits for the next change.
    GiveUp,
}

/// `late` is whether the app may still be drawing its window, `tries` how many looks came to nothing
/// so far.
fn verdict(
    probe: &Probe,
    shown: Option<&Probe>,
    pending: Option<&Probe>,
    late: bool,
    tries: &mut u8,
) -> Verdict {
    let like = |other: &Probe| other.reading.same_shape(&probe.reading);
    if late
        && probe.reading.is_blank()
        && shown.is_some_and(|shown| !shown.reading.is_blank())
    {
        // Waiting for the app is no failed try: there have to be some left for when it counts.
        *tries = 0;
        return Verdict::NotDrawn;
    }
    if shown.is_some_and(like) {
        return Verdict::Same;
    }
    // An app that told where its buttons are and no longer does is closing, or has no time: they
    // are still there.
    let less = shown.is_some_and(|shown| shown.told) && !probe.told;
    // What Windows or the app itself says of the buttons needs no second look to be believed, and
    // so the lights are there as soon as the window is.
    // That goes for a window that has those of the last one so far, too.
    if (shown.is_none_or(|shown| !shown.told) && probe.told)
        || (pending.is_some_and(like) && !less)
    {
        return Verdict::Show;
    }
    if *tries < MOST_READS {
        return Verdict::LookAgain;
    }
    *tries = 0;
    Verdict::GiveUp
}

/// When a bar is looked at after a click in the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looks {
    None,
    /// Soon, and once more with no other click.
    Soon,
    /// Only once no other click comes.
    Last,
}

/// A click in the app may give its bar something else at its start, or something in place of all of it.
/// One that Windows draws has the name of the window there, which is told of, and all of one with tabs is
/// moved whatever is in it. As every look holds up the app for a frame or two, one that goes on being
/// clicked with its bar staying as it is, as one that is drawn in, is only looked at once that is over:
/// `clicks` is how many came before this one.
fn looks_after_click(shown: Option<&Probe>, clicks: u8) -> Looks {
    if !shown.is_some_and(|shown| !shown.standard && !shown.reading.tabs) {
        return Looks::None;
    }
    if clicks < MOST_CLICK_LOOKS { Looks::Soon } else { Looks::Last }
}

/// Whether a bar that is gone is looked at now: the user last did something `input` ago, and it was last
/// looked at `look` ago. That is right after they did, once more as what they closed has faded, and now
/// and then while they go on, as with the pointer. Never with nothing done since.
fn look_after_input(input: Duration, look: Duration) -> bool {
    let ms = Duration::from_millis;
    if look > input {
        return input >= ms(100) || look >= ms(1000);
    }
    input - look < ms(350) && input >= ms(400)
}

/// How long ago the user last touched the mouse or the keyboard, wherever that was.
fn since_input() -> Duration {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: Reads one number into a structure of the size it says, and the clock it is of.
    let ago = unsafe {
        if !GetLastInputInfo(&raw mut last).as_bool() {
            return Duration::ZERO;
        }
        GetTickCount().wrapping_sub(last.dwTime)
    };
    Duration::from_millis(u64::from(ago))
}

/// The wait before the next look at a bar with something over it, after `looks` in a row that found
/// it as it was: ever longer, and none in the end.
fn look_under_cover(looks: u32) -> Option<Duration> {
    let longer = COVERED_LOOK * 2u32.pow(looks.min(8));
    (looks < MOST_COVERED_LOOKS).then(|| longer.min(COVERED_LOOK_LATE))
}

struct ReadJob {
    raw: isize,
    shift: i32,
    scale: f32,
    shown: Option<Shown>,
    undress: bool,
    line: Line,
}

/// Looks at an app's bar, for which it may have to wait: one that is starting, or hung, does not
/// answer for a while.
fn read_bar(job: ReadJob) {
    let hwnd = window(job.raw);
    let seen = alive_or_wait_needed(hwnd).then(|| wait_for(hwnd)).flatten();
    let seen = seen.map(|busy| (look(hwnd, job.shift, job.scale, job.shown, job.undress), busy));
    job.line.say(Word::Looked(job.raw, seen));
}

/// Whether `hwnd` is still live and on screen when a reader worker picks up its queued job.
fn alive_or_wait_needed(hwnd: HWND) -> bool {
    alive(hwnd) && !is_away(hwnd)
}

/// Whether nothing of the window is on the screen: there is nothing to look at.
fn is_away(hwnd: HWND) -> bool {
    // SAFETY: Plain reads.
    unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || is_cloaked(hwnd) }
}

/// Whether the windows of `app` get the lights.
fn wants(preferences: &WindowButtonsPreferences, app: AppExe) -> bool {
    // Mako's own apps draw them already.
    preferences.on_the_left
        // But for a browser under this name, which the tests open for Mako itself to leave alone.
        && (!app.as_str().starts_with("mako-") || cfg!(test) && app.as_str() == "mako-chrome.exe")
        && !preferences.left_out.contains(app)
}

/// The apps that have a window now and could have the lights, for Settings to list.
pub(crate) fn open_apps() -> Vec<AppExe> {
    let everywhere = WindowButtonsPreferences {
        on_the_left: true,
        ..Default::default()
    };
    top_level_windows()
        .into_iter()
        .filter(|hwnd| is_app_window(*hwnd) && !is_cloaked(*hwnd))
        .filter_map(app_of)
        .filter(|app| wants(&everywhere, *app))
        .collect()
}

fn top_level_windows() -> Vec<HWND> {
    unsafe extern "system" fn add(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector below, alive for the whole enumeration.
        unsafe { (*(found.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: See `add`.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut windows as isize)) };
    windows
}

/// The program of a window: for a packaged app, the app rather than the frame around it.
pub(crate) fn app_of(hwnd: HWND) -> Option<AppExe> {
    AppExe::new(&window_exe_path(hwnd)?)
}

/// Whether the window can be minimized and zoomed.
fn boxes_of(hwnd: HWND) -> u32 {
    // SAFETY: Plain read.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    style & (WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0)
}

fn window(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn id_of(hwnd: HWND) -> WindowId {
    WindowId(hwnd.0 as usize as _)
}

/// Whether the pointer may be moved: never by a test, but by one run over real apps when asked.
fn may_move_pointer() -> bool {
    #[cfg(test)]
    return tests::MOVES_POINTER.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(test))]
    true
}

#[cfg(test)]
mod tests {
    /// Set by a run over real apps that is told it may move the pointer, with `MAKO_STRIP_POINTER`.
    pub(super) static MOVES_POINTER: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    use super::*;

    #[test]
    fn mako_and_the_apps_left_out_keep_their_buttons() {
        let app = |name: &str| AppExe::new(name).unwrap();
        let mut preferences = WindowButtonsPreferences {
            on_the_left: true,
            ..Default::default()
        };
        assert!(wants(&preferences, app("notepad.exe")));
        assert!(!wants(&preferences, app(r"C:\mako\mako-finder.exe")));
        preferences.left_out.set(app("notepad.exe"), true);
        assert!(!wants(&preferences, app("Notepad.exe")));
        assert!(wants(&preferences, app("code.exe")));
        preferences.on_the_left = false;
        assert!(!wants(&preferences, app("code.exe")));
    }

    #[test]
    fn cloaked_popups_wait_for_snap_backs_and_never_exceed_their_cap() {
        let t0 = Instant::now();
        assert_eq!(popup_reveal_at(t0, t0, false), t0 + POPUP_SETTLE_MIN);
        // An early snap-back stays at least until POPUP_SETTLE_MIN.
        let t_early = t0 + Duration::from_millis(20);
        assert_eq!(popup_reveal_at(t0, t_early, true), t0 + POPUP_SETTLE_MIN);
        // A late snap-back extends by POPUP_SNAP_QUIET so the app settles cleanly before reveal.
        let t_late = t0 + Duration::from_millis(60);
        assert_eq!(popup_reveal_at(t0, t_late, true), t_late + POPUP_SNAP_QUIET);
        // Repeated snap-backs are bounded by POPUP_SETTLE_MAX.
        let t_cap = t0 + Duration::from_millis(110);
        assert_eq!(popup_reveal_at(t0, t_cap, true), t0 + POPUP_SETTLE_MAX);
    }

    #[test]
    fn popups_only_shift_when_anchored_to_the_moved_title_bar_piece() {
        // Steam-like window at 100% DPI: 32px title bar, 267px moved piece (Steam..Ajuda).
        let frame = ScreenRect::new(100, 50, 1366, 768);
        let (height, cut, scale) = (32, 267, 1.0);

        // Title-bar dropdowns (Steam, Exibir, Ajuda) open right at/below the 32px bar.
        let steam_menu = ScreenRect::new(108, 78, 180, 260);
        let ajuda_menu = ScreenRect::new(340, 82, 160, 180);
        assert!(popup_from_moved(steam_menu, frame, height, cut, scale));
        assert!(popup_from_moved(ajuda_menu, frame, height, cut, scale));

        // Tab hover card slightly below the bar (8px gap).
        let tab_card = ScreenRect::new(160, 90, 240, 140);
        assert!(popup_from_moved(tab_card, frame, height, cut, scale));

        // Second-row nav bar dropdowns (e.g. Steam LOJA / BIBLIOTECA below the 32px title bar)
        // must never be shifted even right after clicking a title-bar menu.
        let library_menu = ScreenRect::new(240, 122, 200, 220);
        assert!(!popup_from_moved(library_menu, frame, height, cut, scale));
        assert!(!popup_near_bar_y(library_menu, frame, height, scale));

        // Unshifted right-side title-bar controls (e.g. profile/notifications) must not shift.
        let right_menu = ScreenRect::new(1120, 82, 200, 240);
        assert!(!popup_from_moved(right_menu, frame, height, cut, scale));

        // Unrelated same-PID window to the left or above must not shift.
        let left_window_popup = ScreenRect::new(20, 80, 160, 200);
        assert!(!popup_from_moved(left_window_popup, frame, height, cut, scale));
        let above_window_popup = ScreenRect::new(140, -180, 160, 150);
        assert!(!popup_from_moved(above_window_popup, frame, height, cut, scale));

        // Upward-flipped title-bar menu whose bottom still meets the bar is accepted.
        let flipped_menu = ScreenRect::new(120, -100, 160, 160);
        assert!(popup_from_moved(flipped_menu, frame, height, cut, scale));

        // Scales proportionally at 150% DPI.
        let (h150, cut150, s150) = (48, 400, 1.5);
        let bar_menu_150 = ScreenRect::new(120, 110, 240, 300);
        let second_row_150 = ScreenRect::new(260, 158, 260, 300);
        assert!(popup_from_moved(bar_menu_150, frame, h150, cut150, s150));
        assert!(!popup_from_moved(second_row_150, frame, h150, cut150, s150));
    }

    fn bar(height: i32, blank: bool) -> Probe {
        let ink = vec![0xFF20_2124; height as usize];
        let sizes = (900, height, height / 2, 755);
        Probe {
            frame: shell_core::ScreenRect::new(0, 0, 900, 500),
            reading: read::Reading::kept(sizes, read::Room::Free, false, blank, ink.clone(), ink.clone(), ink),
            standard: false,
            told: true,
            grips: Vec::new(),
            menu: false,
            pressed: paint::Pressed::default(),
            bare: false,
            stays_dressed: false,
            answers: probe::Answers::default(),
        }
    }

    #[test]
    fn a_window_that_was_there_before_mako_is_shown_as_it_is() {
        let (kept, now) = (bar(40, false), bar(52, true));
        let mut tries = 1;
        assert_eq!(verdict(&now, Some(&kept), None, false, &mut tries), Verdict::LookAgain);
        assert_eq!(verdict(&now, Some(&kept), Some(&now), false, &mut tries), Verdict::Show);
        // With nothing but its colours new, at once.
        assert_eq!(verdict(&now, Some(&bar(52, false)), None, false, &mut tries), Verdict::Same);
    }

    #[test]
    fn waiting_for_an_app_to_draw_leaves_tries_for_when_it_has() {
        let (kept, now) = (bar(40, false), bar(52, true));
        let mut tries = 0;
        // Windows that move, come forward and change their names as Mako starts are looked at often.
        for _ in 0..MOST_READS * 2 {
            tries += 1;
            assert_eq!(verdict(&now, Some(&kept), None, true, &mut tries), Verdict::NotDrawn);
        }
        tries += 1;
        assert_eq!(verdict(&now, Some(&kept), None, false, &mut tries), Verdict::LookAgain);
        tries += 1;
        assert_eq!(verdict(&now, Some(&kept), Some(&now), false, &mut tries), Verdict::Show);
    }

    #[test]
    fn a_click_is_a_reason_to_look_at_a_bar_the_app_draws() {
        assert_eq!(looks_after_click(Some(&bar(40, false)), 0), Looks::Soon);
        assert_eq!(looks_after_click(None, 0), Looks::None, "there is nothing on it to be in the way");
        let standard = Probe { standard: true, ..bar(30, false) };
        assert_eq!(looks_after_click(Some(&standard), 0), Looks::None);
        let mut tabs = bar(40, false);
        tabs.reading.tabs = true;
        assert_eq!(looks_after_click(Some(&tabs), 0), Looks::None);
        // Stroke after stroke in an app that is drawn in: not at each of them.
        for clicks in [MOST_CLICK_LOOKS, u8::MAX] {
            assert_eq!(looks_after_click(Some(&bar(40, false)), clicks), Looks::Last);
        }
    }

    /// A photo is open and the user does things now and then: the bar is looked at a few times for each,
    /// and not once more for as long as nothing is done.
    #[test]
    fn a_bar_that_is_gone_is_only_looked_at_after_something_was_done() {
        let looks = |inputs: &[u64], until: u64| {
            let mut looks = vec![0u64];
            for now in (0..until).step_by(WATCH_MS as usize) {
                let Some(input) = inputs.iter().rev().find(|at| **at <= now) else {
                    continue;
                };
                let last = *looks.last().unwrap();
                if look_after_input(Duration::from_millis(now - input), Duration::from_millis(now - last)) {
                    looks.push(now);
                }
            }
            looks.split_off(1)
        };
        // One key: at once, and as what it closed has faded.
        let key = looks(&[5000], 600_000);
        assert_eq!(key.len(), 2, "{key:?}");
        assert!(key[0] - 5000 <= 250 && key[1] - 5000 <= 650, "{key:?}");
        // The pointer goes on for ten seconds: about once in each.
        let pointer: Vec<u64> = (5000..15_000).step_by(8).collect();
        let moved = looks(&pointer, 600_000).len();
        assert!((8..=13).contains(&moved), "{moved}");
        assert!(looks(&[], 600_000).is_empty());
    }

    #[test]
    fn a_bar_that_never_looks_the_same_twice_is_given_up() {
        let (kept, mut tries) = (bar(40, false), MOST_READS);
        assert_eq!(verdict(&bar(52, false), Some(&kept), None, false, &mut tries), Verdict::GiveUp);
        assert_eq!(tries, 0);
    }

    #[test]
    fn a_bar_that_stays_covered_is_looked_at_ever_less_and_then_no_more() {
        let waits: Vec<Duration> = (0..1000).map_while(look_under_cover).collect();
        assert_eq!(waits[0], COVERED_LOOK, "it may still be moving");
        assert!(waits.is_sorted() && waits.last() == Some(&COVERED_LOOK_LATE));
        assert_eq!(waits.len(), MOST_COVERED_LOOKS as usize);
        assert!(look_under_cover(u32::MAX).is_none());
        let all: Duration = waits.iter().sum();
        assert!(all > Duration::from_secs(30), "longer than one looks for something: {all:?}");
    }

    /// Puts the lights on the windows of some apps for a while, without the Dock, to look at
    /// them: `MAKO_STRIP_APPS` is a list of programs with commas, `MAKO_STRIP_SECONDS` how long.
    /// `MAKO_STRIP_BARS` is a file of bars to start with, as Mako keeps them.
    /// Every other app that is open is left out.
    #[test]
    #[ignore = "puts windows over those of other apps"]
    fn title_strip_live() {
        use windows::Win32::UI::WindowsAndMessaging::{
            PostMessageW, SC_CLOSE, SC_MINIMIZE, WM_SYSCOMMAND,
        };

        crate::dpi::enable_per_monitor_v2();
        let moves = std::env::var_os("MAKO_STRIP_POINTER").is_some();
        MOVES_POINTER.store(moves, std::sync::atomic::Ordering::Relaxed);
        let chosen: Vec<AppExe> = std::env::var("MAKO_STRIP_APPS")
            .unwrap_or_default()
            .split(',')
            .filter_map(AppExe::new)
            .collect();
        assert!(!chosen.is_empty(), "MAKO_STRIP_APPS names no app");
        let seconds = std::env::var("MAKO_STRIP_SECONDS")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .unwrap_or(20);

        let left_out = top_level_windows()
            .into_iter()
            .filter(|hwnd| is_app_window(*hwnd))
            .filter_map(app_of)
            .filter(|app| !chosen.contains(app))
            .collect();

        let preferences = WindowButtonsPreferences {
            on_the_left: true,
            left_out,
        };
        let look = TitleStripLook {
            dark: true,
            accent: AccentColor::Blue,
        };
        // With the animations of the windows, as in the Dock.
        let animator = std::env::var_os("MAKO_STRIP_ANIMATE").map(|_| {
            let settings = shell_core::WindowAnimationSettings::default();
            let mut animator = crate::win_anim::WindowAnimator::new(Default::default());
            animator.apply_settings(settings);
            animator
        });
        let (actions, asked) = channel();
        let service = TitleStripService::start(preferences, look, actions, DockWakeHandle(0));
        assert!(service.is_some());
        let until = Instant::now() + Duration::from_secs(seconds);
        while let Ok(action) = asked.recv_timeout(until.saturating_duration_since(Instant::now())) {
            println!("{action:?}");
            let (id, command) = match action {
                TitleStripAction::Minimize(id) => (id, SC_MINIMIZE),
                TitleStripAction::Close(id) => (id, SC_CLOSE),
                TitleStripAction::Press(id) => {
                    if let Some(animator) = &animator {
                        animator.window_pressed(id);
                    }
                    continue;
                }
                TitleStripAction::Zoom(id) => {
                    match &animator {
                        Some(animator) => animator.start_zoom(id, Box::new(move || zoom_now(id))),
                        None => zoom_now(id),
                    }
                    continue;
                }
            };
            let (what, none) = (WPARAM(command as usize), LPARAM(0));
            // SAFETY: What the Dock would do, without its animation.
            let _ = unsafe { PostMessageW(Some(window(id.0 as isize)), WM_SYSCOMMAND, what, none) };
        }
        drop(service);
    }

    /// Drags the window `MAKO_DRAG_TARGET` names (in hexadecimal) by its bar, as a mouse that tells
    /// where it is a thousand times a second would, with a pointer of its own: the real one is not
    /// touched. `MAKO_STRIP_APPS` names its app. Tells where the window ended up each time, and
    /// whether anything was left of what stood in for it.
    #[test]
    #[ignore = "drags a window of another app; run by hand on the second display"]
    fn drag_live() {
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
            GWL_EXSTYLE, PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WS_EX_LAYERED,
        };
        use windows::core::BOOL;

        crate::dpi::enable_per_monitor_v2();
        let Some(raw) = std::env::var("MAKO_DRAG_TARGET")
            .ok()
            .and_then(|hex| isize::from_str_radix(hex.trim_start_matches("0x"), 16).ok())
        else {
            return;
        };
        let target = window(raw);
        let app = app_of(target).expect("an app");
        let left_out = top_level_windows()
            .into_iter()
            .filter(|hwnd| is_app_window(*hwnd))
            .filter_map(app_of)
            .filter(|other| *other != app)
            .collect();
        let preferences = WindowButtonsPreferences { on_the_left: true, left_out };
        let look = TitleStripLook { dark: true, accent: AccentColor::Blue };
        let (actions, asked) = channel();
        let service = TitleStripService::start(preferences, look, actions, DockWakeHandle(0));
        assert!(service.is_some());
        // With the animations of the windows, as Mako has them, with `MAKO_STRIP_ANIMATE`.
        let animator = std::env::var_os("MAKO_STRIP_ANIMATE").map(|_| {
            let mut animator = crate::win_anim::WindowAnimator::new(Default::default());
            animator.apply_settings(shell_core::WindowAnimationSettings::default());
            animator
        });
        let _passes = std::thread::spawn(move || {
            while let Ok(action) = asked.recv() {
                if let (TitleStripAction::Press(id), Some(animator)) = (action, &animator) {
                    animator.window_pressed(id);
                }
            }
        });
        std::thread::sleep(Duration::from_secs(3));

        // The widest of the strip's windows is the ground, over all of the bar.
        unsafe extern "system" fn add(hwnd: HWND, found: LPARAM) -> BOOL {
            // SAFETY: `found` is the vector below, alive for the whole enumeration.
            unsafe { (*(found.0 as *mut Vec<HWND>)).push(hwnd) };
            true.into()
        }
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: See `add`.
        let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
        // Ours, not those of a Mako that runs meanwhile over the same window.
        let ours = |hwnd: &HWND| {
            let mut pid = 0;
            // SAFETY: Plain read into a local.
            unsafe { GetWindowThreadProcessId(*hwnd, Some(&raw mut pid)) };
            pid == std::process::id()
        };
        let owned_strip = |hwnd: &HWND| {
            // SAFETY: Plain reads.
            unsafe { GetWindow(*hwnd, GW_OWNER) }.is_ok_and(|owner| owner == target)
                && crate::window_query::class_name(*hwnd) == "MakoTitleStrip"
                && ours(hwnd)
        };
        let ground = all
            .into_iter()
            .filter(owned_strip)
            .filter_map(|hwnd| Some((hwnd, crate::window_query::window_rect(hwnd)?)))
            .max_by_key(|(_, rect)| rect.width)
            .map(|(hwnd, _)| hwnd)
            .expect("the strip");

        let post = |message: u32, held: usize, at: POINT| {
            *surface::VIRTUAL.lock().unwrap() = Some(at);
            let rect = crate::window_query::window_rect(ground).unwrap();
            let (x, y) = (at.x - rect.x, at.y - rect.y);
            let packed = ((y as u16 as isize) << 16) | (x as u16 as isize);
            // SAFETY: A message to our own window, as the mouse would have it.
            let _ = unsafe { PostMessageW(Some(ground), message, WPARAM(held), LPARAM(packed)) };
        };
        let left = 1;
        // `MAKO_DRAG_LONG`: one slow drag of some seconds, as a window carried across a display.
        // `MAKO_DRAG_MS` makes it that long, back and forth every two seconds.
        let long: u64 = std::env::var("MAKO_DRAG_MS").ok().and_then(|it| it.parse().ok()).unwrap_or(3000);
        let long = [(1, long, 100)];
        let drags: &[(i32, u64, u64)] = if std::env::var_os("MAKO_DRAG_LONG").is_some() {
            &long
        } else {
            &[(2, 100, 150), (2, 100, 150), (4, 60, 100), (1, 300, 100)]
        };
        for &(step, held_ms, after_ms) in drags {
            let before = crate::window_query::frame_rect(target).unwrap();
            let rect = crate::window_query::window_rect(ground).unwrap();
            let from = POINT { x: rect.x + 300, y: rect.y + rect.height / 2 };
            post(WM_LBUTTONDOWN, left, from);
            let start = Instant::now();
            let mut at = from;
            for ms in 1..=held_ms {
                // Slow, it goes a pixel every few milliseconds.
                if held_ms > 1000 && ms % 5 != 0 {
                    while start.elapsed() < Duration::from_millis(ms) {
                        std::hint::spin_loop();
                    }
                    continue;
                }
                let back = held_ms > 1000 && (ms / 2000) % 2 == 1;
                at.x += if back { -step } else { step };
                post(WM_MOUSEMOVE, left, at);
                while start.elapsed() < Duration::from_millis(ms) {
                    std::hint::spin_loop();
                }
            }
            let let_go = at;
            post(WM_LBUTTONUP, 0, let_go);
            for ms in 1..=after_ms {
                at.x += step;
                post(WM_MOUSEMOVE, 0, at);
                while start.elapsed() < Duration::from_millis(held_ms + ms) {
                    std::hint::spin_loop();
                }
            }
            std::thread::sleep(Duration::from_millis(700));
            let after = crate::window_query::frame_rect(target).unwrap();
            // SAFETY: Plain read.
            let style = unsafe { GetWindowLongPtrW(target, GWL_EXSTYLE) };
            let stand_ins = {
                let mut all: Vec<HWND> = Vec::new();
                // SAFETY: See `add`.
                let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
                all.iter().filter(|hwnd| crate::window_query::class_name(**hwnd) == "MakoStandIn").count()
            };
            println!(
                "DRAG step {step}: let go {} px along, the window went {} px; clear still: {}; stand-ins left: {stand_ins}",
                let_go.x - from.x,
                after.x - before.x,
                style & WS_EX_LAYERED.0 as isize != 0,
            );
            *surface::VIRTUAL.lock().unwrap() = None;
            // Back where it was.
            let outer = crate::window_query::window_rect(target).unwrap();
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: The window put back where it was.
            let _ = unsafe {
                SetWindowPos(target, None, outer.x - (after.x - before.x), outer.y, 0, 0, flags)
            };
            std::thread::sleep(Duration::from_millis(600));
        }
        drop(service);
    }

    /// The bars of some windows as they are and as they would be, one under the other, without
    /// putting anything on the screen: `MAKO_STRIP_WINDOWS` is a list of handles in hexadecimal,
    /// `MAKO_STRIP_PREVIEW` the folder for the pictures.
    #[test]
    #[ignore = "reads the windows of other apps"]
    fn title_strip_preview() {
        crate::dpi::enable_per_monitor_v2();
        // What the app says is in the piece of its bar that moves.
        if let Ok(name) = std::env::var("MAKO_STRIP_ITEMS") {
            let hwnd = window(isize::from_str_radix(name.trim(), 16).unwrap());
            let frame = crate::window_query::frame_rect(hwnd).unwrap();
            let cut = std::env::var("MAKO_STRIP_CUT").ok().and_then(|it| it.parse().ok());
            let piece = shell_core::ScreenRect::new(frame.x, frame.y, cut.unwrap_or(268), 32);
            let (tx, rx) = std::sync::mpsc::channel();
            let ask = items::start(move |answer| {
                if let items::Answer::Listed(_, items) = answer {
                    let _ = tx.send(items);
                }
            });
            ask.send(items::Ask::List(hwnd.0 as isize, piece, 1.0)).unwrap();
            let listed = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
            println!("frame {frame:?} piece {piece:?}: {} items", listed.len());
            for item in listed {
                println!("item {:?} at {:?}", item.name, item.rect);
            }
            return;
        }
        // How alike looks in a row are, with nothing done to the window: a bar whose colours differ
        // from one look to the next keeps the strips looking.
        if let Ok(name) = std::env::var("MAKO_STRIP_LOOKS") {
            let hwnd = window(isize::from_str_radix(name.trim(), 16).unwrap());
            let mut last: Option<read::Reading> = None;
            for n in 0..8 {
                let look = probe::look(hwnd, paint::ROOM as i32, 1.0, None, false);
                if let probe::Look::Bar(probe) = look {
                    let now = probe.reading;
                    if let Some(last) = &last {
                        let differ: Vec<usize> = (0..now.tint.len().min(last.tint.len()))
                            .filter(|&x| now.tint[x] != last.tint[x])
                            .collect();
                        let shown = differ.iter().take(6).collect::<Vec<_>>();
                        println!(
                            "look {n}: tint same {} ({} columns differ, from {shown:?}), left ink same {}",
                            now.is_of_the_tint_of(last),
                            differ.len(),
                            now.left_ink == last.left_ink
                        );
                    }
                    last = Some(now);
                } else {
                    println!("look {n}: {}", format!("{look:?}").chars().take(30).collect::<String>());
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            return;
        }
        let to = std::path::PathBuf::from(std::env::var_os("MAKO_STRIP_PREVIEW").unwrap());
        for name in std::env::var("MAKO_STRIP_WINDOWS").unwrap().split(',') {
            let hwnd = window(isize::from_str_radix(name.trim(), 16).unwrap());
            let shift = paint::ROOM as i32;
            let (reading, width, height, rgb) = probe::preview(hwnd, shift, 1.0);
            println!("{name} {reading}");
            std::fs::write(
                to.join(format!("{}.png", name.trim())),
                crate::test_png::encode_png(width as u32, height as u32, &rgb),
            )
            .unwrap();
        }
    }
}
