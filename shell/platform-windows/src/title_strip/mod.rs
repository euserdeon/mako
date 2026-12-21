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
mod strip;
mod surface;
mod under;

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mako_chrome::TrafficLightRasterCache;
use shell_core::tiling::TileHistory;
use shell_core::{AccentColor, AppExe, WindowButtonsPreferences, WindowId};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    GetCurrentThreadId, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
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
use self::strip::{Aside, A_CHANGE, NEW_WINDOW, Opened, Part, Strip};
use self::surface::{Seen, Sink, Surface};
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
/// How many apps' bars are remembered.
const MOST_KNOWN: usize = 48;
/// How soon a bar with something over it is looked at again, and at most how often in a row with
/// nothing new: a palette goes after a while, but what covers the bar may also be there to stay, and
/// each look has the app draw itself once more.
const COVERED_LOOK: Duration = Duration::from_millis(220);
const COVERED_LOOK_LATE: Duration = Duration::from_millis(1500);
const MOST_COVERED_LOOKS: u32 = 30;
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
        // In tenths of microseconds, from now.
        let soon = -5_000;
        // SAFETY: Our own timer, and a time read during the call.
        unsafe { SetWaitableTimer(self.0, &raw const soon, 0, None, None, false) }.ok()?;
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
    /// Asks where the text cursor of the app is.
    Caret,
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
    tip: Option<Surface>,
    preview: Option<Surface>,
    displays: Vec<MonitorEntry>,
    history: TileHistory,
    lights: TrafficLightRasterCache,
    known: Vec<Known>,
    /// Apps whose bar is left as it is, with the class of the window.
    alone: Vec<(AppExe, String)>,
    /// To the thread that asks apps where their text cursor is, once one was asked.
    carets: Option<Sender<CaretOf>>,
    /// To the thread that asks them what is in their bar, and where the last press was.
    asks: Option<Sender<Ask>>,
    pressed_at: POINT,
    last_frame: Option<Instant>,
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
            tip: None,
            preview: None,
            displays: all_monitors_metrics(),
            history: TileHistory::default(),
            lights: TrafficLightRasterCache::new(),
            known: known::load(MOST_KNOWN),
            alone: Vec::new(),
            carets: None,
            asks: None,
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
        self.look_around();

        let pace = Pace::new();
        loop {
            let wait = self.wait();
            // A window that is dragged is looked for all the time: Windows tells of each step some
            // milliseconds late, and a frame has few.
            let chased = self.strips.iter().any(Strip::is_dragged);
            let turn = pace.as_ref().filter(|_| chased).and_then(Pace::next);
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
            for seen in self.sink.take() {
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
            slow(since, || "tasks due".to_string());
        }
    }

    /// Milliseconds until there is something to do: forever when there is nothing.
    fn wait(&self) -> u32 {
        let moving = |strip: &Strip| !strip.hidden && strip.anim.is_animating();
        if self.strips.iter().any(moving) {
            return 0;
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
        if self.index(hwnd).is_some() || is_own_window(hwnd) || !is_app_window(hwnd) {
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
        let (hwnd, ms) = (strip.target, if tabs { TABS_SETTLE_MS } else { ms });
        self.later(hwnd, Task::Read, ms);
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
        if (strip.is_dragged() || strip.is_lifted()) && strip.shown.is_some() {
            let hwnd = strip.target;
            return self.later(hwnd, Task::Read, 60);
        }
        strip.reading = true;
        let (raw, shift, scale) = (strip.target.0 as isize, strip.shift, strip.scale);
        let shown = strip.shown.as_ref().map(|shown| Shown {
            cut: shown.reading.cut(),
            middle: shown.reading.middle,
            height: shown.reading.height,
            across: shown.reading.across,
            tabs: shown.reading.tabs,
            guessed: strip.guessed,
            exact: !strip.guessed && shown.told && !shown.standard,
        });
        let undress = !app_of(strip.target)
            .is_some_and(|app| self.draw_their_own.contains(&(app, class_name(strip.target))));
        let line = self.line.clone();
        let spawned = std::thread::Builder::new()
            .name("mako-title-read".into())
            .spawn(move || {
                let seen = wait_for(window(raw))
                    .map(|busy| (look(window(raw), shift, scale, shown, undress), busy));
                line.say(Word::Looked(raw, seen));
            });
        if spawned.is_err() {
            self.strips[index].reading = false;
        }
    }

    /// What a look came to, and when the next one is: one that comes after what was drawn late
    /// is the one that counts.
    fn looked(&mut self, hwnd: HWND, look: Look) {
        let own = matches!(look, Look::Own);
        self.take_look(hwnd, look);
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
        // An app may bring its window up late, with nothing to tell of it.
        strip.stack(false);
        strip.tries = strip.tries.saturating_add(1);
        let tries = strip.tries;
        if !matches!(look, Look::Covered(..)) {
            strip.covered_looks = 0;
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
                strip.refresh(probe);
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
        }
    }

    /// Every strip goes where its window is, in front or behind, and looks like it.
    fn in_order(&mut self) {
        // SAFETY: Plain read.
        self.front = unsafe { GetForegroundWindow() };
        let mut turned = Vec::new();
        for strip in &mut self.strips {
            let front = strip.in_front();
            if strip.chrome.on_focus_changed(front) {
                if strip.back() {
                    strip.place();
                    strip.reflect(false);
                }
                strip.show_kept_look();
                strip.retarget();
                turned.push(strip.target);
            }
            strip.keep_reflected();
            strip.stack(false);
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
        if matches!(self.held, Held::Window { strip, .. } if strip == hwnd) {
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
        let frame = strip.frame;
        let from_here = rect.width > 30
            && rect.height > 20
            && rect.x < frame.x + cut + strip.shift
            && rect.y < frame.y + height + (60.0 * strip.scale) as i32;
        if !shown || window_pid(hwnd) != strip.pid || !from_here {
            return;
        }
        let placed = &mut self.opened.placed;
        let known = placed.iter().position(|(other, _)| *other == hwnd);
        if known.is_some_and(|n| placed[n].1 == rect.x) || placed.len() > 6 {
            return;
        }
        let x = rect.x + strip.shift;
        match known {
            Some(n) => placed[n].1 = x,
            None => placed.push((hwnd, x)),
        }
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: A menu that is up for a moment; only its place changes.
        let _ = unsafe { SetWindowPos(hwnd, None, x, rect.y, 0, 0, flags) };
        strip.go_under(hwnd);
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
        let Some(index) = self.index(hwnd) else {
            return;
        };
        match task {
            Task::Read | Task::ReadLate => self.read(index),
            Task::OrderSoon | Task::Order | Task::OrderLate => {}
            Task::Renew => self.strips[index].reflect(true),
            Task::Still => {
                let held = matches!(self.held, Held::Window { strip, .. } if strip == hwnd);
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
        if moving {
            // SAFETY: One step for each frame of the display.
            let _ = unsafe { DwmFlush() };
        }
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

/// The wait before the next look at a bar with something over it, after `looks` in a row that found
/// it as it was: ever longer, and none in the end.
fn look_under_cover(looks: u32) -> Option<Duration> {
    let longer = COVERED_LOOK * 2u32.pow(looks.min(8));
    (looks < MOST_COVERED_LOOKS).then(|| longer.min(COVERED_LOOK_LATE))
}

/// Whether nothing of the window is on the screen: there is nothing to look at.
fn is_away(hwnd: HWND) -> bool {
    // SAFETY: Plain reads.
    unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() }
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

    /// The bars of some windows as they are and as they would be, one under the other, without
    /// putting anything on the screen: `MAKO_STRIP_WINDOWS` is a list of handles in hexadecimal,
    /// `MAKO_STRIP_PREVIEW` the folder for the pictures.
    #[test]
    #[ignore = "reads the windows of other apps"]
    fn title_strip_preview() {
        crate::dpi::enable_per_monitor_v2();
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
