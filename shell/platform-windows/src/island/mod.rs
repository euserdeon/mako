//! The island at the top of the display: its windows, what it hears of, and its frames. What it
//! shows and how it moves is `shell_core::island`'s.
//!
//! It is drawn in a window that takes no clicks, and pressed in another that is not seen and is
//! only as large as it. With nothing to show the first is hidden and the second is a strip two
//! pixels tall at the edge: the thread then sleeps until something happens.

mod carrier;
mod drags;
mod files;
mod glyphs;
mod lyrics;
mod notices;
mod paint;
pub(crate) mod pictures;
mod sound;
mod stats;

pub(crate) use stats::{cpu_times, memory_used, share_busy};

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::text::{FontFace, TextEngine};
use shell_core::calendar::{
    CalendarData, Date, DateTime, Runtime as CalendarRuntime, TimeOfDay, agenda,
    compute_menu_bar_live_pill,
};
use shell_core::{
    ClipboardEntry, Island, IslandDisplay, IslandGeometry, IslandLists, IslandLook, IslandModule, IslandMusic, IslandNews, IslandTab, IslandView, Language,
    MediaPlaybackState, MenuBarHideMode, MonitorMetrics, ScreenRect, Song, SystemHudEvent, ui_strings,
};
use shell_ports::FontSourcePort;
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_VOLUME_DOWN, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, HWND_TOPMOST,
    IDC_ARROW, IsWindowVisible, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_DISPLAYCHANGE, WM_ERASEBKGND,
    WM_COPYDATA, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::alerts::AlertLook;
use crate::clipboard::ClipboardFeed;
use crate::dcomp::DCompContext;
use crate::dock_capture::{CaptureSource, LeftOut};
use crate::dock_edge::{full_screen_window, windows_cover};
use crate::elevation::{is_elevated, spawn_as_user};
use crate::launcher::docks::bars_on;
use crate::finder_fonts::Win32FontSource;
use crate::glass_menu::gpu::{GlassText, MenuMaterial, MenuShader};
use crate::glass_menu::{HighResTimer, primary_refresh_period};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::ole_drag::{OleInitGuard, drag_button_is_down, start_ole_file_drag, start_ole_text_drag};
use crate::probe_dwm_visual::capture_log;
use crate::system_status::{
    LocalClockNow, MediaCommand, MediaTimeline, MediaWatcher, copy_text_to_clipboard,
    query_media_playback, query_media_timeline, seek_media, send_media_command,
    set_media_playing,
};
use crate::{all_monitors_metrics, primary_monitor_metrics, system_ui_language};

pub use self::carrier::{CARRIES_FOR_ISLAND, carry_for_island};

use self::carrier::Taking;
use self::drags::DragWatch;
use self::files::{Brought, What};
use self::lyrics::{Finder, Found};
use self::notices::{Notice, NoticeWatch};
use self::paint::{CLIPS, Facts, Ink, Page, Painter, Place, PointerState, Target};
use self::sound::Hearing;
use self::stats::{Readings, Stats};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_ISLAND_WAKE: u32 = WM_APP + 70;
const WM_ISLAND_MEDIA: u32 = WM_APP + 71;
const WM_ISLAND_COPIED: u32 = WM_APP + 72;
const WM_ISLAND_RAISE: u32 = WM_APP + 73;
const WM_ISLAND_LOOK: u32 = WM_APP + 74;

/// How large the window it is drawn in is, in DIPs at its own size: the open island, with room for
/// its shadow, its overshoot and the drop.
const WINDOW: (f32, f32) = (640.0, 400.0);
/// Where the pointer finds it at the edge while there is nothing of it: how wide and tall.
const FINDER: (f32, i32) = (190.0, 2);
/// How far down a window under it begins at most, in DIPs.
const UNDER: f32 = 40.0;
/// How often it is looked at what fills its display, for what happens without a word.
const BEHIND_EVERY: Duration = Duration::from_secs(5);
/// How far the pointer goes with the button down before it drags, in pixels.
const DRAG_BEGINS: i32 = 5;
/// How long something dragged is over it before it opens, and not only passes by.
const CARRIED_AFTER: Duration = Duration::from_millis(140);
/// How often it is looked at where something dragged is.
const CARRIED_EVERY: Duration = Duration::from_millis(60);
/// How far around it what is dragged finds it, in DIPs: with it in hand one aims less well.
const CARRIED_NEAR: f32 = 12.0;
/// How near it has to come for somebody to be ready to take it, in DIPs.
const CARRIED_COMES: f32 = 320.0;
/// How often it is asked again where what plays is, which is counted in between.
const TIMELINE_EVERY: Duration = Duration::from_secs(8);
/// And with the words to be sung in time: the player may have been told to go elsewhere.
const TIMELINE_FOR_LYRICS: Duration = Duration::from_secs(3);
/// A player says the name of a new song before its length: it is asked twice, this far apart.
const TIMELINE_AGAIN: Duration = Duration::from_millis(500);
/// A player's word on where it is may be off by this much, in seconds, with nobody having moved it.
const TIMELINE_STRAYS: f32 = 0.4;
/// How often the words are painted further, and how often while they move.
const LYRICS_EVERY: Duration = Duration::from_millis(33);
const LYRICS_MOVE_EVERY: Duration = Duration::from_millis(16);
/// How often it is looked at whether the open island lost a press to something else. No window
/// hears of those, and it closes before the pointer could press twice.
const PRESSED_EVERY: Duration = Duration::from_millis(16);
/// How often the moving bars are drawn.
const BARS_EVERY: Duration = Duration::from_millis(40);
/// And how often it is listened whether a song that went quiet goes on: a pause in it is short, and
/// a player that says it plays, with no sound for longer than `LONG_QUIET`, may go on saying so.
const QUIET_EVERY: Duration = Duration::from_millis(120);
const LONG_QUIET: Duration = Duration::from_secs(10);
const LONG_QUIET_EVERY: Duration = Duration::from_millis(600);
/// How long a player has to do as it was told, until which it is taken for done.
const PLAYER_ANSWERS: Duration = Duration::from_millis(1200);
/// What is coming up takes the island this many minutes before.
const SOON_MINUTES: i64 = 15;

/// The window it is pressed in, for `raise`.
static PRESSED: AtomicIsize = AtomicIsize::new(0);
/// The window it is drawn in, while that shows.
static DRAWN: AtomicIsize = AtomicIsize::new(0);

/// The menu bar came back above everything: the island goes above it again.
pub(crate) fn raise() {
    post(PRESSED.load(Ordering::Acquire), WM_ISLAND_RAISE);
}

/// Something of Mako's own took the whole display, or gives it back: the island looks at that now.
pub(crate) fn look_behind() {
    post(PRESSED.load(Ordering::Acquire), WM_ISLAND_LOOK);
}

/// The lowest of the island's windows, which a bar goes behind and never over: it is drawn right
/// where the island is. None while there is nothing of it, or it has fallen under an app itself.
pub(crate) fn lowest_window() -> Option<HWND> {
    [&DRAWN, &PRESSED]
        .map(|window| HWND(window.load(Ordering::Acquire) as *mut c_void))
        .into_iter()
        // SAFETY: Plain read; a window that is gone does not show.
        .find(|&window| !window.is_invalid() && unsafe { IsWindowVisible(window) }.as_bool())
        .filter(|&window| !crate::z_order::is_covered(window, &[]))
}

fn post(window: isize, message: u32) {
    if window != 0 {
        // SAFETY: Posting is safe from any thread, to a window that is gone as well.
        let _ = unsafe {
            PostMessageW(Some(HWND(window as *mut c_void)), message, WPARAM(0), LPARAM(0))
        };
    }
}

enum Command {
    Look(Box<AlertLook>),
    Event(SystemHudEvent),
    Calendar,
    /// The sound comes out of something else.
    Output(String),
    Timeline(Option<MediaTimeline>),
    /// What plays, asked for.
    Media(Box<MediaPlaybackState>),
    Lyrics(Song, Found),
    /// How busy the computer is.
    Stats(Stats),
    Notice(Box<Notice>),
    Quit,
}

/// Tells the island of something, from any thread.
#[derive(Clone)]
pub struct IslandHandle {
    commands: Sender<Command>,
    window: isize,
}

impl IslandHandle {
    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            post(self.window, WM_ISLAND_WAKE);
        }
    }

    /// The sound comes out of `name` now.
    pub fn show_output(&self, name: String) {
        self.send(Command::Output(name));
    }

    /// Windows came, went or moved: something may fill its display now.
    pub fn look_behind(&self) {
        post(self.window, WM_ISLAND_LOOK);
    }

    /// The volume or the brightness changed.
    pub fn show(&self, event: SystemHudEvent) {
        self.send(Command::Event(event));
    }
}

/// The running island. Dropped, it is gone.
pub struct IslandService {
    handle: IslandHandle,
    thread: Option<JoinHandle<()>>,
}

impl IslandService {
    /// `capture`: the Dock's view of the desktop, which its glass is seen through.
    pub fn start(
        look: AlertLook,
        capture: Option<CaptureSource>,
        clipboard: Option<ClipboardFeed>,
    ) -> Option<Self> {
        Self::start_on(look, capture, clipboard, None)
    }

    /// `only_on`: the display it is kept on, for a test.
    pub(crate) fn start_on(
        look: AlertLook,
        capture: Option<CaptureSource>,
        clipboard: Option<ClipboardFeed>,
        only_on: Option<MonitorMetrics>,
    ) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-island".into())
            .spawn({
                let sender = commands.clone();
                move || run(inbox, sender, look, capture, clipboard, ready, only_on)
            })
            .ok()?;
        let window = started.recv().ok().filter(|window| *window != 0)?;
        Some(Self {
            handle: IslandHandle { commands, window },
            thread: Some(thread),
        })
    }

    pub fn handle(&self) -> IslandHandle {
        self.handle.clone()
    }

    /// Its settings, the theme or the language changed.
    pub fn set_look(&self, look: AlertLook) {
        self.handle.send(Command::Look(Box::new(look)));
    }

    /// Windows came, went or moved.
    pub fn look_behind(&self) {
        self.handle.look_behind();
    }

    /// The calendar or its timers changed.
    pub fn calendar_changed(&self) {
        self.handle.send(Command::Calendar);
    }
}

impl Drop for IslandService {
    fn drop(&mut self) {
        self.handle.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            crate::msg_wait::join_answering_messages(thread, deadline);
        }
    }
}

/// What the windows heard since it was last looked at.
#[derive(Clone, PartialEq, Debug)]
enum Heard {
    /// The pointer, in the window's pixels.
    At(i32, i32),
    Left,
    Down(i32, i32),
    Pressed(i32, i32),
    /// The button went down there and the pointer away with it.
    Dragged(i32, i32),
    /// Something begins or ends being dragged, anywhere.
    Drags(bool),
    Dropped(Brought),
    /// In notches, away from the user.
    Wheel(i32),
    Media,
    Copied,
    Display,
    /// Other windows are where it is.
    Behind,
    Raise,
    Frame,
}

thread_local! {
    static HEARD: RefCell<Vec<Heard>> = const { RefCell::new(Vec::new()) };
    static WATCHED: Cell<bool> = const { Cell::new(false) };
    /// Where the button went down, until it comes up or the pointer goes away with it.
    static DOWN: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

fn hear(heard: Heard) {
    HEARD.with_borrow_mut(|all| {
        // Only where the pointer is now matters.
        let again = matches!(
            (&heard, all.last()),
            (Heard::At(..), Some(Heard::At(..))) | (Heard::Behind, Some(Heard::Behind))
        );
        if again {
            all.pop();
        }
        all.push(heard);
    });
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let point = || {
        let part = |shift: u32| i32::from(((lparam.0 >> shift) & 0xFFFF) as i16);
        (part(0), part(16))
    };
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if !WATCHED.get() {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: This thread's own window.
                WATCHED.set(unsafe { TrackMouseEvent(&mut track) }.is_ok());
            }
            let (x, y) = point();
            if let Some((from_x, from_y)) = DOWN.get()
                && (x - from_x).abs().max((y - from_y).abs()) > DRAG_BEGINS
            {
                DOWN.set(None);
                hear(Heard::Dragged(from_x, from_y));
            }
            hear(Heard::At(x, y));
        }
        WM_MOUSELEAVE => {
            WATCHED.set(false);
            DOWN.set(None);
            hear(Heard::Left);
        }
        WM_LBUTTONDOWN => {
            let at = point();
            DOWN.set(Some(at));
            hear(Heard::Down(at.0, at.1));
        }
        WM_LBUTTONUP => {
            let (x, y) = point();
            if DOWN.take().is_some() {
                hear(Heard::Pressed(x, y));
            }
        }
        WM_COPYDATA => {
            if let Some(brought) = carrier::handed_over(lparam) {
                hear(Heard::Dropped(brought));
                return LRESULT(1);
            }
        }
        WM_MOUSEWHEEL => hear(Heard::Wheel(i32::from((wparam.0 >> 16) as i16) / 120)),
        WM_ISLAND_MEDIA => hear(Heard::Media),
        WM_ISLAND_COPIED => hear(Heard::Copied),
        WM_ISLAND_RAISE => hear(Heard::Raise),
        WM_ISLAND_LOOK => hear(Heard::Behind),
        WM_DISPLAYCHANGE => hear(Heard::Display),
        WM_APP_LIVE_FRAME => hear(Heard::Frame),
        WM_ISLAND_WAKE => {}
        // SAFETY: Everything else is as any window has it.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Whether a button is down, or was pressed since this was last asked.
fn pressed_since() -> bool {
    // All of them are asked, so that none is left over for the next time.
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .map(|key| {
            // SAFETY: Plain read.
            unsafe { GetAsyncKeyState(i32::from(key.0)) != 0 }
        })
        .contains(&true)
}

const CLASS: PCWSTR = w!("MakoIsland");

fn make_window(title: PCWSTR, style: WINDOW_EX_STYLE, r: ScreenRect) -> Option<HWND> {
    static CLASS_THERE: OnceLock<()> = OnceLock::new();
    // SAFETY: The class is registered once, and its windows belong to this thread.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        CLASS_THERE.get_or_init(|| {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: module.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
        });
        let always = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        CreateWindowExW(
            always | style,
            CLASS,
            title,
            WS_POPUP,
            r.x,
            r.y,
            r.width,
            r.height,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()
    }
}

fn show_window(hwnd: HWND, shown: bool) {
    // SAFETY: This thread's own window.
    let _ = unsafe { ShowWindow(hwnd, if shown { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
}

struct OwnWindow(HWND);

impl Drop for OwnWindow {
    fn drop(&mut self) {
        // SAFETY: This thread's own window.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The window the island is drawn in, on one display.
struct Drawn {
    // Lets go of the window before it goes.
    shader: MenuShader,
    /// Black, it is no part of what the menu bar's glass is seen through, which would be drawn for
    /// each bar of the music otherwise.
    _unseen: Option<LeftOut>,
    glass: bool,
    rect: ScreenRect,
    overlay: Vec<u32>,
    /// Where on it anything was painted last.
    painted: ScreenRect,
    shown: bool,
    hwnd: OwnWindow,
}

impl Drawn {
    /// `capture` is the Dock's, and `look` whether the island is seen through as it is.
    fn new(
        ctx: &DCompContext,
        rect: ScreenRect,
        capture: Option<&CaptureSource>,
        look: IslandLook,
    ) -> Option<Self> {
        // Only with both do clicks and the pointer go on to the apps below it.
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = OwnWindow(make_window(w!("Mako Island"), style, rect)?);
        // SAFETY: This thread's own window.
        let _ = unsafe { SetLayeredWindowAttributes(hwnd.0, COLORREF(0), 255, LWA_ALPHA) };
        // Screen captures see it, as they do the Dock.
        crate::glass_popup::configure_capture_visible(hwnd.0);
        let seen_through = if look == IslandLook::Glass {
            crate::glass_popup::try_create_dwm_shader(Some(ctx), hwnd.0, rect, capture, "island")
                .map(|boxed| *boxed)
        } else {
            None
        };
        let glass = seen_through.is_some();
        // With no view of the desktop to be had it is black.
        let shader = match seen_through {
            Some(shader) => shader,
            None => MenuShader::opaque(ctx, hwnd.0, rect).ok()?,
        };
        let unseen = capture.filter(|_| !glass).and_then(|source| source.leave_out(hwnd.0));
        Some(Self {
            shader,
            _unseen: unseen,
            glass,
            rect,
            overlay: vec![0; (rect.width * rect.height) as usize],
            painted: ScreenRect::new(0, 0, 0, 0),
            shown: false,
            hwnd,
        })
    }
}

struct Runtime {
    island: Island,
    look: AlertLook,
    capture: Option<CaptureSource>,
    clipboard: Option<ClipboardFeed>,
    ctx: DCompContext,
    pressed: OwnWindow,
    pressed_rect: Option<ScreenRect>,
    drawn: Option<Drawn>,
    /// The window before that one, until it is there to be seen.
    worn: Option<Drawn>,
    painter: Painter,
    /// The view that goes, as it was painted.
    going: Vec<u32>,
    /// The large one of the two, as it is at rest: drawn once, however small it is made.
    resting: Vec<u32>,
    /// Which that is, and whether on dark.
    rests: Option<(IslandView, bool)>,
    facts: Facts,
    media: Option<MediaWatcher>,
    /// When it was last asked where what plays is, and how often of this song.
    timeline_asked: Option<Instant>,
    timeline_asks: u32,
    /// The player has not answered yet: it is not asked again on top of that.
    timeline_awaited: bool,
    /// Single lazily started worker that queries SMTC playback timelines (avoids spawning a thread every 3 s).
    time_worker: Option<mpsc::SyncSender<()>>,
    hearing: Hearing,
    /// What plays has no sound: it was paused, whatever its player says.
    quiet: bool,
    /// When the player was told to play or to pause, and has not said that it did.
    told_player: Option<Instant>,
    /// Looks for the words of what plays, while they are wanted at all.
    finder: Option<Finder>,
    /// What plays, as the player has it, and the song the words there are of.
    song: Song,
    words_of: Song,
    /// When the words last moved, and the line the small island is as wide as.
    lyrics_moved: Instant,
    lyric_wide: Option<(usize, f32)>,
    notices: Option<NoticeWatch>,
    /// Hears of what is dragged, while there is a tray to bring it to.
    drag_watch: Option<DragWatch>,
    /// Something is dragged somewhere.
    drags: bool,
    /// It is over the island, since then.
    may_carry: Option<Instant>,
    /// The island opened for it.
    carried: bool,
    /// Somebody is there to take it, where the island itself may not.
    has_carrier: bool,
    own: IslandHandle,
    calendar: (CalendarData, CalendarRuntime),
    readings: Option<Readings>,
    display: MonitorMetrics,
    hovered: Option<Target>,
    pressed_target: Option<Target>,
    system_lang: Language,
    full_screen: Option<isize>,
    started: Instant,
    /// When what changes with the second, and with the minute, was last looked at.
    second: Option<Instant>,
    minute: Option<Instant>,
    /// Until when the open island shows the volume or the brightness.
    level_until: Option<Instant>,
    was_open: bool,
    /// Something other than what moves by itself changed.
    dirty: bool,
    /// The words go on to another line.
    lyrics_go_on: bool,
    only_on: Option<MonitorMetrics>,
}

impl Runtime {
    fn lang(&self) -> Language {
        self.look.appearance.menu_bar.language.resolve(self.system_lang)
    }

    fn set_look(&mut self, look: AlertLook) {
        self.look = look;
        let prefs = self.look.appearance.island;
        self.island.set_prefs(prefs);
        let window = self.pressed.0.0 as isize;
        if prefs.has(IslandModule::Music) != self.media.is_some() {
            self.media = prefs.has(IslandModule::Music).then(|| {
                let watcher = MediaWatcher::start(MediaPlaybackState::default());
                watcher.on_change(move || post(window, WM_ISLAND_MEDIA));
                watcher
            });
            if self.media.is_none() {
                self.take_media(MediaPlaybackState::default());
            }
        }
        if prefs.has(IslandModule::Files) != self.drag_watch.is_some() {
            self.drag_watch = prefs.has(IslandModule::Files).then(DragWatch::start).flatten();
            self.drags = false;
        }
        if prefs.has(IslandModule::Notices) != self.notices.is_some() {
            self.notices = prefs
                .has(IslandModule::Notices)
                .then(|| {
                    let own = self.own.clone();
                    NoticeWatch::start(move |notice| own.send(Command::Notice(Box::new(notice))))
                })
                .flatten();
        }
        if let Some(feed) = &self.clipboard {
            let wanted = prefs.has(IslandModule::Clipboard);
            feed.on_copy(wanted.then(|| -> Box<dyn Fn() + Send> {
                Box::new(move || post(window, WM_ISLAND_COPIED))
            }));
            self.facts.clips =
                if wanted { clip_lines(feed, &self.painter.text) } else { Vec::new() };
        }
        // It may be another size or made of something else.
        self.worn = self.drawn.take();
        self.find_display();
        self.look_at_full_screen();
        self.look_at_calendar();
        self.recolor();
        self.dirty = true;
    }

    fn recolor(&mut self) {
        let wanted = self.island.prefs().cover_color;
        self.facts.cover =
            self.facts.media.cover().filter(|_| wanted).and_then(paint::cover_color);
    }

    fn take_media(&mut self, mut media: MediaPlaybackState) {
        // What it was told a moment ago is on its way: an answer from before it would only blink.
        let same = media.title == self.song.title && media.artist == self.song.artist;
        if self.told_player.is_some_and(|at| at.elapsed() < PLAYER_ANSWERS) && same {
            media.playing = self.facts.media.playing;
        } else {
            self.told_player = None;
        }
        self.hearing.forget();
        if (&media.title, &media.artist) != (&self.song.title, &self.song.artist) {
            let (title, artist) = (media.title.clone(), media.artist.clone());
            self.song = Song { title, artist, length: 0.0 };
            self.words_of = Song::default();
            self.facts.lyrics = self.facts.lyrics.take().map(|_| Found::Looking);
        }
        let text = &self.painter.text;
        media.title = text.without_missing(&media.title, FontFace::Semibold);
        media.artist = text.without_missing(&media.artist, FontFace::Regular);
        self.island.set_music(match media.active && !media.title.is_empty() {
            true if media.playing => IslandMusic::Playing,
            true => IslandMusic::Paused,
            false => IslandMusic::None,
        });
        self.facts.media = media;
        (self.facts.timeline, self.timeline_asked, self.timeline_asks) = (None, None, 0);
        self.recolor();
        self.dirty = true;
    }

    fn look_at_calendar(&mut self) {
        let now = LocalClockNow::now();
        let at = DateTime {
            date: Date::new(now.year, now.month, now.day),
            time: TimeOfDay::new(now.hour, now.minute),
        };
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let lang = self.lang();
        let (data, runtime) = &self.calendar;
        let soon = compute_menu_bar_live_pill(data, runtime, at, ms, lang, true, SOON_MINUTES);
        let next = agenda(data, runtime, at, ms, lang, CLIPS);
        self.island.set_timer(soon.is_some());
        let clock = format!("{:02}:{:02}", now.hour, now.minute);
        self.facts.day = (now.day, usize::from(now.weekday_sun0 % 7));
        // Small it has no clock, and nothing is drawn for a minute that went by.
        self.dirty |= (&self.facts.soon, &self.facts.agenda) != (&soon, &next)
            || (self.facts.clock != clock && has_clock(self.island.view()));
        (self.facts.soon, self.facts.agenda, self.facts.clock) = (soon, next, clock);
    }

    /// The display it is to be on.
    fn find_display(&mut self) {
        let display = self.only_on.unwrap_or_else(|| match self.island.prefs().display {
            IslandDisplay::Main => primary_monitor_metrics(),
            IslandDisplay::Pointer => {
                let mut at = POINT::default();
                // SAFETY: Plain read.
                let _ = unsafe { GetCursorPos(&mut at) };
                all_monitors_metrics()
                    .into_iter()
                    .map(|entry| entry.metrics)
                    .find(|display| contains(display.screen_rect, at.x, at.y))
                    .unwrap_or_else(primary_monitor_metrics)
            }
        });
        if display != self.display {
            self.display = display;
            self.drawn = None;
            self.pressed_rect = None;
            self.dirty = true;
        }
    }

    fn look_at_full_screen(&mut self) {
        self.full_screen = full_screen_window(self.display.screen_rect, self.full_screen);
        let hide = self.island.prefs().hide;
        // Only looked for when it matters: every window is asked.
        let under = hide == MenuBarHideMode::WithWindow && windows_cover(self.place_at_top());
        self.island.set_behind(self.full_screen.is_some(), under);
        self.island.set_aside(crate::mission_control::is_open());
    }

    /// Where a window would lie under the small island: from a little below the bar up.
    fn place_at_top(&self) -> ScreenRect {
        let (screen, dpi) = (self.display.screen_rect, self.display.dpi_scale);
        let (wide, tall) = ((FINDER.0 * dpi) as i32, (UNDER * dpi) as i32);
        ScreenRect::new(screen.x + (screen.width - wide) / 2, screen.y, wide, tall)
    }

    fn tell(&mut self, news: IslandNews) {
        // It stays where it is while it is open.
        if !self.island.view().is_open() {
            self.find_display();
        }
        self.look_at_full_screen();
        let level = matches!(news, IslandNews::Volume | IslandNews::Brightness);
        if self.island.view().is_open() && level {
            self.facts.level = Some(news);
            self.level_until = Some(Instant::now() + Duration::from_millis(1600));
        }
        self.island.tell(news);
        self.dirty = true;
    }

    fn event(&mut self, event: SystemHudEvent) {
        match event {
            SystemHudEvent::Volume { percent, muted } => {
                (self.facts.volume, self.facts.muted) = (percent, muted);
                self.tell(IslandNews::Volume);
            }
            SystemHudEvent::Brightness { percent } => {
                self.facts.brightness = percent;
                self.tell(IslandNews::Brightness);
            }
            SystemHudEvent::MediaTrack { .. } => {}
        }
    }

    /// Pixels to a DIP of the island's own drawing.
    fn scale(&self) -> f32 {
        self.display.dpi_scale * self.island.prefs().scale()
    }

    /// Where `(x, y)` in the pressed window is on the island, in its own DIPs.
    fn local(&self, x: i32, y: i32) -> Option<(f32, f32)> {
        let (rect, screen) = (self.pressed_rect?, self.display.screen_rect);
        let (size, scale) = (self.island.size_of(self.island.view()), self.scale());
        let middle = screen.x as f32 + screen.width as f32 * 0.5;
        let x = ((rect.x + x) as f32 - middle) / scale + size.0 * 0.5;
        let top = self.island.geometry_at_rest().top * self.display.dpi_scale;
        Some((x, (y as f32 - top) / scale))
    }

    /// What is pressed at `(x, y)` in the pressed window.
    fn target_at(&self, x: i32, y: i32) -> Option<Target> {
        let (x, y) = self.local(x, y)?;
        let view = self.island.view();
        let (size, count) = (self.island.size_of(view), (self.facts.clips.len(), self.facts.files.all().len()));
        let tabs: Vec<IslandTab> = self.island.tabs().collect();
        paint::targets(view, size, &tabs, self.island.prefs(), count)
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(target, _)| target)
    }

    fn press(&mut self, x: i32, y: i32) {
        self.dirty = true;
        let target = self.target_at(x, y);
        if !self.island.view().is_open() && target.is_none() {
            let rest = self.island.geometry_at_rest();
            let screen = self.display.screen_rect;
            let from_middle = self.pressed_rect.map_or(0.0, |rect| {
                (rect.x + x) as f32 - screen.x as f32 - screen.width as f32 * 0.5
            });
            let on_drop = self.island.companion().is_some()
                && from_middle > rest.width * 0.5 * self.display.dpi_scale;
            let tab = if on_drop { IslandTab::Music } else { self.island.pressed_opens() };
            self.island.open(tab);
            return;
        }
        match target {
            Some(Target::Tab(tab) | Target::Card(tab)) => {
                if tab == IslandTab::Files {
                    self.facts.files.forget_gone();
                }
                self.island.open(tab);
            }
            Some(Target::Seek) => self.seek(x, y),
            Some(Target::File(index)) => {
                if let Some(kept) = self.facts.files.all().get(index) {
                    match (&kept.what, kept.link()) {
                        (_, Some(link)) => files::open(link),
                        (What::File(path), _) => files::open(&path.to_string_lossy()),
                        (What::Text(text), _) => {
                            copy_text_to_clipboard(text);
                        }
                    }
                    self.island.close();
                }
            }
            Some(Target::Discard(index)) => self.facts.files.discard(index),
            Some(Target::OpenNotice) => self.answer(Notice::open),
            Some(Target::DismissNotice) => self.answer(Notice::dismiss),
            Some(Target::Previous) => send_media_command(MediaCommand::Previous),
            Some(Target::PlayPause) => {
                self.turn_playing();
                set_media_playing(self.facts.media.playing);
                self.told_player = Some(Instant::now());
            }
            Some(Target::Next) => send_media_command(MediaCommand::Next),
            Some(Target::Lyrics) => self.switch_lyrics(),
            Some(Target::Clip(index)) => self.copy_again(index),
            None => {}
        }
    }

    fn answer(&mut self, with: fn(&Notice)) {
        if let Some(notice) = &self.facts.notice {
            with(notice);
        }
        self.island.silence();
    }

    fn seek(&mut self, x: i32, y: i32) {
        let Some((x, _)) = self.local(x, y) else {
            return;
        };
        if let Some((timeline, _)) = &mut self.facts.timeline {
            let to = paint::along_time(x, self.island.size_of(self.island.view())) * timeline.length;
            (timeline.at, timeline.read) = (to, Instant::now());
            off_thread("mako-island-seek", move || seek_media(to));
        }
    }

    /// Out of the tray, to wherever it is dropped.
    fn drag(&mut self, x: i32, y: i32) {
        let Some(Target::File(index)) = self.target_at(x, y) else {
            return;
        };
        let Some(what) = self.facts.files.all().get(index).map(|kept| kept.what.clone()) else {
            return;
        };
        // Returns once it is dropped; the windows go on being heard meanwhile.
        let dragged = match what {
            What::File(path) => start_ole_file_drag(&[path], false).map_err(|e| e.to_string()).err(),
            What::Text(text) => start_ole_text_drag(&text).map_err(|e| e.to_string()).err(),
        };
        if let Some(error) = dragged {
            capture_log(&format!("island: not dragged: {error}"));
        }
        self.facts.files.forget_gone();
        self.island.set_hovered(self.pointer_is_over());
        self.dirty = true;
    }

    fn pointer_is_over(&self) -> bool {
        let mut at = POINT::default();
        // SAFETY: Plain read.
        let _ = unsafe { GetCursorPos(&mut at) };
        self.pressed_rect.is_some_and(|rect| contains(rect, at.x, at.y))
    }

    /// Follows what is dragged from anywhere, and opens for it once it is over the island.
    fn follow_carried(&mut self, now: Instant) {
        if !self.drags {
            return;
        }
        if !drag_button_is_down() {
            (self.drags, self.carried, self.may_carry) = (false, false, None);
            self.has_carrier = false;
            self.island.set_hovered(self.pointer_is_over());
            return;
        }
        self.call_carrier();
        let over = self.carried_is_over();
        if self.carried && self.island.view().is_open() {
            self.island.set_hovered(over);
            return;
        }
        self.carried = false;
        if !over {
            self.may_carry = None;
        } else if now.duration_since(*self.may_carry.get_or_insert(now)) >= CARRIED_AFTER {
            self.may_carry = None;
            self.look_at_full_screen();
            if self.full_screen.is_none() && !self.island.is_aside() {
                self.carried = true;
                self.facts.files.forget_gone();
                self.island.open(IslandTab::Files);
                self.island.set_hovered(true);
            }
        }
    }

    /// Has somebody take what comes near, when this process has rights that keep it from it.
    fn call_carrier(&mut self) {
        let comes = (CARRIED_COMES * self.display.dpi_scale) as i32;
        if self.has_carrier || !is_elevated() || !self.carried_is_within(comes) {
            return;
        }
        self.has_carrier = true;
        let island = self.pressed.0.0 as isize;
        off_thread("mako-island-carrier", move || {
            let arguments = carrier::arguments(HWND(island as *mut c_void));
            if let Ok(mako) = std::env::current_exe() {
                let _ = spawn_as_user(&mako, &arguments);
            }
        });
    }

    fn carried_is_within(&self, near: i32) -> bool {
        let mut at = POINT::default();
        // SAFETY: Plain read.
        let _ = unsafe { GetCursorPos(&mut at) };
        self.pressed_rect.is_some_and(|r| {
            let around =
                ScreenRect::new(r.x - near, r.y - near, r.width + 2 * near, r.height + 2 * near);
            contains(around, at.x, at.y)
        })
    }

    fn carried_is_over(&self) -> bool {
        let mut at = POINT::default();
        // SAFETY: Plain read.
        let _ = unsafe { GetCursorPos(&mut at) };
        let dpi = self.display.dpi_scale;
        self.pressed_rect.is_some_and(|rect| contains(catches(rect, dpi), at.x, at.y))
    }

    fn take_lyrics(&mut self, song: &Song, found: Found) {
        if self.facts.lyrics.is_none() || !lyrics::same(song, &self.words_of) {
            return;
        }
        let text = &self.painter.text;
        self.facts.lyrics = Some(match found {
            Found::Words(words) => {
                let mut words = (*words).clone();
                if words.keep(|ch| text.can_draw(ch, FontFace::Semibold)) {
                    Found::Words(words.into())
                } else {
                    Found::Nothing
                }
            }
            found => found,
        });
        self.lyric_wide = None;
        self.facts.lyric_row = 0.0;
        self.dirty = true;
    }

    /// Plays if it was paused and the other way around, before the player says so.
    fn turn_playing(&mut self) {
        let now = Instant::now();
        let playing = !self.facts.media.playing;
        self.facts.media.playing = playing;
        if let Some((timeline, _)) = &mut self.facts.timeline {
            (timeline.at, timeline.read, timeline.playing) = (timeline.at(now), now, playing);
        }
        self.hearing.forget();
        self.quiet = false;
        self.island.set_music(if playing { IslandMusic::Playing } else { IslandMusic::Paused });
        self.dirty = true;
    }

    /// Hears whether what plays is to be heard, while that is seen on the island.
    fn listen(&mut self, now: Instant) {
        if self.told_player.is_some_and(|at| now.duration_since(at) >= PLAYER_ANSWERS) {
            // By now it did, or will not: what it says itself counts, whatever was pressed.
            self.told_player = None;
            let own = self.own.clone();
            off_thread("mako-island-media", move || {
                own.send(Command::Media(Box::new(query_media_playback())));
            });
        }
        let listens = self.facts.media.playing && self.shows_music();
        if listens {
            self.hearing.listen(now);
        }
        let quiet = listens && self.hearing.is_quiet(now);
        if quiet != self.quiet {
            self.quiet = quiet;
            self.dirty = true;
            // It goes on from wherever it is by now.
            self.timeline_asked = None;
        }
    }

    fn shows_music(&self) -> bool {
        matches!(self.island.view(), IslandView::Music | IslandView::Open(IslandTab::Music))
    }

    /// Shows the words of the song, or not, and has Settings know.
    fn switch_lyrics(&mut self) {
        let prefs = &mut self.look.appearance.island;
        prefs.lyrics = !prefs.lyrics;
        let (prefs, on) = (*prefs, prefs.lyrics);
        self.island.set_prefs(prefs);
        self.dirty = true;
        if self.only_on.is_none() {
            off_thread("mako-island-choice", move || {
                let pipe = shell_ipc::default_dock_pipe_name();
                let chosen = shell_ipc::FinderMessage::SetIslandLyrics { on };
                let _ = shell_ipc::send_finder_message(&pipe, &chosen);
            });
        }
    }

    fn copy_again(&mut self, index: usize) {
        let Some(feed) = &self.clipboard else {
            return;
        };
        if let Some(clip) = feed.last(CLIPS).into_iter().nth(index)
            && copy_text_to_clipboard(&clip.text)
        {
            let line = self.facts.clips.remove(index.min(self.facts.clips.len() - 1));
            self.facts.clips.insert(0, line);
            self.island.close();
            self.island.tell(IslandNews::Copied);
        }
    }

    fn heard(&mut self, heard: Heard) {
        match heard {
            Heard::At(x, y) => {
                if self.island.is_gone() {
                    self.look_at_full_screen();
                }
                self.island.set_hovered(true);
                let hovered = self.target_at(x, y);
                if hovered != self.hovered {
                    self.hovered = hovered;
                    self.dirty = true;
                }
            }
            Heard::Left => {
                self.island.set_hovered(false);
                self.dirty |= self.hovered.take().is_some();
                self.dirty |= self.pressed_target.take().is_some();
            }
            Heard::Down(x, y) => {
                let target = self.target_at(x, y);
                if target != self.pressed_target {
                    self.pressed_target = target;
                    self.dirty = true;
                }
            }
            Heard::Pressed(x, y) => {
                let pressed = self.pressed_target.take();
                self.dirty |= pressed.is_some();
                if self.target_at(x, y) == pressed {
                    self.press(x, y);
                }
            }
            Heard::Dragged(x, y) => {
                self.dirty |= self.pressed_target.take().is_some();
                self.drag(x, y);
            }
            Heard::Drags(begins) => {
                self.drags = begins;
                if !begins {
                    self.has_carrier = false;
                    (self.carried, self.may_carry) = (false, None);
                    self.island.set_hovered(self.pointer_is_over());
                }
            }
            Heard::Dropped(brought) => {
                (self.carried, self.may_carry) = (false, None);
                if self.island.prefs().has(IslandModule::Files) && self.facts.files.take(brought) {
                    self.island.close();
                    self.tell(IslandNews::Dropped);
                }
                self.island.set_hovered(self.pointer_is_over());
            }
            Heard::Wheel(notches) => {
                if self.island.prefs().has(IslandModule::Levels) && !self.island.view().is_open() {
                    turn_volume(notches);
                }
            }
            Heard::Media => {
                if let Some(media) = self.media.as_ref().and_then(MediaWatcher::take) {
                    self.take_media(media);
                }
            }
            Heard::Copied => {
                if let Some(feed) = &self.clipboard {
                    self.facts.clips = clip_lines(feed, &self.painter.text);
                    self.tell(IslandNews::Copied);
                }
            }
            Heard::Display => {
                self.drawn = None;
                self.pressed_rect = None;
                self.find_display();
                self.dirty = true;
            }
            Heard::Raise => self.raise(),
            Heard::Behind => {
                self.look_at_full_screen();
                self.keep_in_front();
            }
            Heard::Frame => {
                if let Some(drawn) = self.drawn.as_mut().filter(|drawn| drawn.shown && drawn.glass)
                {
                    let _ = drawn.shader.present_backdrop();
                }
            }
        }
    }

    /// Both its windows above all others, the one that is pressed on top.
    fn raise(&self) {
        let drawn = self.drawn.as_ref().map(|drawn| drawn.hwnd.0);
        for hwnd in drawn.into_iter().chain([self.pressed.0]) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            // SAFETY: This thread's own windows.
            let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        }
    }

    /// Raises it when a bar or an app got in front of it: not all of them say so.
    fn keep_in_front(&self) {
        let drawn = self.drawn.as_ref().filter(|drawn| drawn.shown).map(|drawn| drawn.hwnd.0);
        let bars = bars_on(self.display.screen_rect);
        if drawn.is_some_and(|hwnd| crate::z_order::is_covered(hwnd, &bars)) {
            self.raise();
        }
    }

    /// Whether how busy the computer is can be seen.
    fn shows_system(&self) -> bool {
        self.island.prefs().has(IslandModule::System)
            && matches!(
                self.island.view(),
                IslandView::System | IslandView::Open(IslandTab::Home | IslandTab::System)
            )
    }

    /// Whether what it shows changes with every second.
    fn counts_seconds(&self) -> bool {
        self.shows_system()
            || matches!(
                self.island.view(),
                IslandView::Timer | IslandView::Open(IslandTab::Home | IslandTab::Agenda)
            )
            || (self.shows_time() && self.facts.media.playing && !self.quiet)
    }

    /// Whether where what plays is makes what is seen another: its line, or the words.
    fn draws_time(&self) -> bool {
        self.island.view() == IslandView::Open(IslandTab::Music) || self.shows_lyrics()
    }

    /// Whether how far what plays is can be seen, or is to be known for its words.
    fn shows_time(&self) -> bool {
        let page = self.island.view() == IslandView::Open(IslandTab::Music);
        self.facts.media.active && (page || self.wants_lyrics())
    }

    fn wants_lyrics(&self) -> bool {
        let media = &self.facts.media;
        let page = self.island.view() == IslandView::Open(IslandTab::Music);
        media.active
            && !media.title.is_empty()
            && (page || media.playing)
            && self.island.prefs().wants_lyrics(page)
    }

    /// Whether words are to be seen now.
    fn shows_lyrics(&self) -> bool {
        self.facts.lyrics.as_ref().is_some_and(|found| found.words().is_some())
            && match self.island.view() {
                IslandView::Open(IslandTab::Music) => true,
                IslandView::Music => self.island.prefs().lyrics_small,
                _ => false,
            }
    }

    /// Looks for the words of what plays, and goes on to the line that is sung.
    fn follow_lyrics(&mut self, now: Instant) {
        let prefs = *self.island.prefs();
        let on = prefs.has(IslandModule::Music) && prefs.lyrics;
        if on != self.facts.lyrics.is_some() {
            self.facts.lyrics = on.then(Found::default);
            self.words_of = Song::default();
            self.dirty = true;
        }
        if !on {
            self.finder = None;
            self.island.set_lyrics(false, None);
            return;
        }
        let timeline = self.facts.timeline;
        if self.wants_lyrics()
            && let Some((timeline, _)) = timeline
        {
            let song = Song { length: timeline.length, ..self.song.clone() };
            if !lyrics::same(&song, &self.words_of) {
                let own = self.own.clone();
                let finder = self.finder.get_or_insert_with(|| {
                    Finder::start(move |song, found| own.send(Command::Lyrics(song, found)))
                });
                finder.ask(song.clone());
                self.words_of = song;
                self.facts.lyrics = Some(Found::Looking);
                self.dirty = true;
            }
        }
        if let Some((timeline, _)) = timeline
            && !self.quiet
        {
            self.facts.sung_at = timeline.at(now) + prefs.lyrics_shift();
        }
        let passed = now.duration_since(self.lyrics_moved).as_secs_f32().min(0.1);
        self.lyrics_moved = now;
        let words = self.facts.lyrics.as_ref().and_then(Found::words).cloned();
        let page = self.island.view() == IslandView::Open(IslandTab::Music);
        let at = self.facts.sung_at;
        let small = words.as_ref().filter(|_| prefs.lyrics_small && self.facts.media.playing);
        let shown = small.and_then(|words| words.shown_at(at));
        let scale = self.scale();
        self.lyric_wide = shown.map(|line| match self.lyric_wide {
            Some((one, wide)) if one == line => (line, wide),
            _ => {
                let text = &small.expect("there is a line of it").lines[line].text;
                (line, self.painter.lyric_width(text, scale))
            }
        });
        self.island.set_lyrics(true, self.lyric_wide.map(|(_, wide)| wide));
        // The next line comes as it begins, or by itself a little before.
        let to = if page { words.and_then(|words| words.line_at(at + 0.15)) } else { shown };
        let facts = &mut self.facts;
        let before = (facts.lyric_row, facts.lyric_there);
        let there = if shown.is_some() { 1.0 } else { 0.0 };
        facts.lyric_there += (there - facts.lyric_there) * (1.0 - (-passed * 11.0).exp());
        if (there - facts.lyric_there).abs() < 0.01 {
            facts.lyric_there = there;
        }
        if let Some(to) = to {
            let left = to as f32 - facts.lyric_row;
            // From far away, or with none to be seen, it is simply there.
            let jumps = left.abs() > 4.0 || left.abs() < 0.012 || (!page && before.1 < 0.05);
            facts.lyric_row += left * if jumps { 1.0 } else { 1.0 - (-passed * 11.0).exp() };
        }
        self.lyrics_go_on |= before != (facts.lyric_row, facts.lyric_there);
    }

    fn ask_for_time(&mut self, now: Instant) {
        let asked = self.timeline_asked;
        let every = match (self.timeline_asks, self.wants_lyrics()) {
            (1, _) => TIMELINE_AGAIN,
            (_, true) => TIMELINE_FOR_LYRICS,
            (_, false) => TIMELINE_EVERY,
        };
        // In silence it stays where it is, whatever its player says.
        let due = self.shows_time()
            && !self.quiet
            && asked.is_none_or(|at| now.duration_since(at) >= every);
        if due && !self.timeline_awaited {
            self.timeline_asked = Some(now);
            self.timeline_asks += 1;
            let worker = self.time_worker.get_or_insert_with(|| {
                let (tx, rx) = mpsc::sync_channel::<()>(1);
                let own = self.own.clone();
                let _ = std::thread::Builder::new()
                    .name("mako-island-time".into())
                    .stack_size(256 * 1024)
                    .spawn(move || {
                        while rx.recv().is_ok() {
                            own.send(Command::Timeline(query_media_timeline()));
                        }
                    });
                tx
            });
            match worker.try_send(()) {
                Ok(()) => self.timeline_awaited = true,
                Err(mpsc::TrySendError::Disconnected(())) => {
                    self.time_worker = None;
                }
                Err(mpsc::TrySendError::Full(())) => {
                    self.timeline_awaited = true;
                }
            }
        }
    }

    fn bars_move(&self) -> bool {
        self.facts.media.playing && !self.quiet && self.shows_music()
    }

    /// Whether a full screen app may have come or gone without a word.
    fn watches_screen(&self) -> bool {
        !self.island.is_gone()
            || self.full_screen.is_some()
            || self.island.prefs().hide == MenuBarHideMode::WithWindow
    }

    /// Whether it goes from display to display with the pointer.
    fn follows_pointer(&self) -> bool {
        self.island.prefs().display == IslandDisplay::Pointer
    }

    /// What has to be looked at now and then, when it is time to.
    fn tend(&mut self, now: Instant) {
        self.dirty |= self.facts.stats.step(now);
        if !self.island.prefs().enabled {
            return;
        }
        self.follow_carried(now);
        let open = self.island.view().is_open();
        if open {
            // Those from before it opened, or on it, are no reason to close.
            let pressed = pressed_since();
            if pressed && self.was_open && self.waits_for_press() {
                self.island.close();
            }
        }
        self.was_open = open;
        self.listen(now);
        self.ask_for_time(now);
        self.follow_lyrics(now);
        let passed = |at: Option<Instant>, time| at.is_none_or(|at| now.duration_since(at) >= time);
        if (self.counts_seconds() || self.watches_screen() || self.follows_pointer())
            && passed(self.second, Duration::from_millis(985))
        {
            self.second = Some(now);
            if self.follows_pointer() && !self.island.view().is_open() {
                self.find_display();
            }
            self.look_at_full_screen();
            self.keep_in_front();
            if self.counts_seconds() {
                self.look_at_calendar();
                self.dirty |= self.shows_time() && !self.bars_move();
            }
            if self.shows_system()
                && let Some(readings) = &self.readings
            {
                readings.ask();
            }
        }
        if self.level_until.is_some_and(|until| now >= until) {
            (self.level_until, self.facts.level) = (None, None);
            self.dirty = true;
        }
        if self.shows_system() {
            let own = self.own.clone();
            self.readings.get_or_insert_with(|| {
                Readings::start(move |stats| own.send(Command::Stats(stats)))
            });
        } else if !self.island.view().is_open() {
            // Open they are kept, for the way back to a page that shows them.
            self.readings = None;
        }
        if passed(self.minute, Duration::from_secs(15)) {
            self.minute = Some(now);
            self.look_at_calendar();
            self.look_at_full_screen();
        }
    }

    /// Whether a press would be somewhere else, and close it.
    fn waits_for_press(&self) -> bool {
        self.island.view().is_open() && !self.carried && !self.pointer_is_over()
    }

    /// How long it may sleep; with nothing to wait for, until something is heard.
    fn rest(&self) -> Option<Duration> {
        if !self.island.prefs().enabled {
            return None;
        }
        let mut rest = Duration::from_secs(15);
        if let Some(left) = self.island.changes_in() {
            rest = rest.min(Duration::from_secs_f32(left.max(0.0)) + Duration::from_millis(1));
        }
        if self.counts_seconds() || self.follows_pointer() {
            let passed = self.second.map_or(Duration::MAX, |at| at.elapsed());
            rest = rest.min(Duration::from_secs(1).saturating_sub(passed));
        } else if self.watches_screen() {
            rest = rest.min(BEHIND_EVERY);
        }
        if let Some(until) = self.level_until {
            rest = rest.min(until.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        }
        if self.island.view().is_open() {
            rest = rest.min(PRESSED_EVERY);
        }
        if self.drags {
            rest = rest.min(CARRIED_EVERY);
        }
        if self.bars_move() {
            rest = rest.min(BARS_EVERY);
        }
        if self.quiet {
            rest = rest.min(listens_every(self.hearing.silent_for(Instant::now())));
        }
        if self.told_player.is_some() {
            rest = rest.min(PLAYER_ANSWERS);
        }
        if self.shows_lyrics() && self.bars_move() {
            let moves = self.facts.lyric_row.fract() != 0.0 || self.facts.lyric_there.fract() != 0.0;
            rest = rest.min(if moves { LYRICS_MOVE_EVERY } else { LYRICS_EVERY });
        }
        if self.timeline_asks == 1 && !self.timeline_awaited && self.shows_time() && !self.quiet {
            rest = rest.min(TIMELINE_AGAIN);
        }
        Some(rest)
    }

    fn measure(&mut self) {
        self.island.set_lists(IslandLists {
            clips: self.facts.clips.len(),
            files: self.facts.files.all().len(),
            agenda: self.facts.agenda.len(),
        });
    }

    /// The window it is pressed in goes where the island is going to be.
    fn place_pressed(&mut self) {
        let (screen, dpi) = (self.display.screen_rect, self.display.dpi_scale);
        // Mission Control has its desktops there, which the pointer is to reach.
        let there = self.island.prefs().enabled
            && !self.island.is_aside()
            && (self.full_screen.is_none()
                || self.island.prefs().hide == MenuBarHideMode::Never
                || self.island.view().is_open());
        let rect = there.then(|| {
            let rest = self.island.geometry_at_rest();
            let middle = screen.x + screen.width / 2;
            if rest.height < 4.0 {
                let wide = (FINDER.0 * dpi) as i32;
                return ScreenRect::new(middle - wide / 2, screen.y, wide, FINDER.1);
            }
            let half = (rest.width * 0.5 * dpi).ceil() as i32;
            let right = if rest.drop[2] > 1.0 {
                ((rest.drop[0] + rest.drop[2]) * dpi).ceil() as i32
            } else {
                half
            };
            // Up to the edge, where the pointer ends up.
            let height = ((rest.top + rest.height) * dpi).ceil() as i32;
            ScreenRect::new(middle - half, screen.y, half + right, height)
        });
        if rect == self.pressed_rect {
            return;
        }
        if let Some(r) = rect {
            let above = Some(HWND_TOPMOST);
            // SAFETY: This thread's own window.
            let _ = unsafe {
                SetWindowPos(self.pressed.0, above, r.x, r.y, r.width, r.height, SWP_NOACTIVATE)
            };
        }
        show_window(self.pressed.0, rect.is_some());
        self.pressed_rect = rect;
    }

    fn beat(&self) -> [f32; 4] {
        if !self.facts.media.playing || self.quiet {
            return [0.22; 4];
        }
        let loud = 0.3 + 0.7 * self.hearing.loud();
        let t = self.started.elapsed().as_secs_f32();
        std::array::from_fn(|i| {
            let i = i as f32;
            let slow = (t * (5.2 + i * 1.7) + i * 2.1).sin();
            let fast = (t * (8.9 - i * 1.3) + i).sin();
            0.2 + (0.4 + 0.38 * (slow * 0.6 + fast * 0.4)) * loud
        })
    }

    fn draw(&mut self) {
        if self.island.is_gone() {
            if let Some(drawn) = self.drawn.as_mut().filter(|drawn| drawn.shown) {
                DRAWN.store(0, Ordering::Release);
                show_window(drawn.hwnd.0, false);
                drawn.shown = false;
            }
            // Glass goes on being given what is behind it for as long as it is there.
            self.drawn.take_if(|drawn| drawn.glass);
            self.worn = None;
            self.dirty = false;
            return;
        }
        let (scale, dpi) = (self.scale(), self.display.dpi_scale);
        let (screen, prefs) = (self.display.screen_rect, *self.island.prefs());
        if self.drawn.is_none() {
            let (wide, tall) =
                ((WINDOW.0 * scale).round() as i32, (WINDOW.1 * scale).round() as i32);
            let left = screen.x + (screen.width - wide) / 2;
            let rect = ScreenRect::new(left, screen.y, wide, tall);
            self.drawn = Drawn::new(&self.ctx, rect, self.capture.as_ref(), prefs.look);
            self.dirty = true;
        }
        self.facts.beat = self.beat();
        if let Some((_, now)) = &mut self.facts.timeline
            && !self.quiet
        {
            *now = Instant::now();
        }
        let (lang, bars_move, has_words) = (self.lang(), self.bars_move(), self.shows_lyrics());
        let Some(drawn) = &mut self.drawn else {
            self.dirty = false;
            return;
        };
        let geometry = self.island.geometry();
        let view = self.island.view();
        let fading = self.island.fading();
        let middle = drawn.rect.width as f32 * 0.5;
        let theme = &self.look.theme;

        // Its body goes on past the edge of the display, so that no edge of it is seen there.
        let past = if geometry.top > 0.0 { 0.0 } else { 80.0 * dpi };
        let half = Vec2::new(geometry.width * 0.5 * dpi, (geometry.height * dpi + past) * 0.5);
        let body = GlassShape {
            center: Vec2::new(middle, (geometry.top + geometry.height) * dpi - half.y),
            half_size: half,
            corner_radius: geometry.radius * dpi,
            exponent: 4.0,
        };
        let drop =
            [middle + geometry.drop[0] * dpi, geometry.drop[1] * dpi, geometry.drop[2] * dpi];
        let words = if drawn.glass {
            let tall = geometry.height * 0.5 * dpi;
            drawn.shader.text_over([middle, geometry.top * dpi + tall, half.x, tall], theme)
        } else {
            GlassText { light: true, shade: 1.0, busy: 0.0, moving: false }
        };
        let accent =
            mako_ui::ThemeTokens::from_appearance(&self.look.appearance, words.light).blue;
        let ink = Ink::new(words.light, accent);

        if fading.is_none() {
            self.rests = None;
        }
        let settled_open = view.is_open()
            && fading.is_none()
            && self.island.sliding().is_none()
            && self.island.between_pages().is_none();
        let paints = self.dirty
            || fading.is_some()
            || words.moving
            || (self.island.is_moving() && !settled_open);
        let moves = bars_move || std::mem::take(&mut self.lyrics_go_on);
        let mut upload = None;
        if paints || moves {
            let covers = covered(drawn.rect, &geometry, dpi);
            let region = union(drawn.painted, covers);
            drawn.painted = covers;
            upload = Some(region);
            let t = ui_strings(lang);
            let tabs: Vec<IslandTab> = self.island.tabs().collect();
            let pointer = PointerState {
                hovered: self.hovered,
                pressed: self.pressed_target,
            };
            let facts = &self.facts;
            let (w, h) = (drawn.rect.width as usize, drawn.rect.height as usize);
            // What is open is laid out as it will be; the rest goes along with the island's edges.
            let place = |view: IslandView| {
                let own = prefs.scale();
                let size = if view.is_open() {
                    self.island.size_of(view)
                } else {
                    (geometry.width / own, geometry.height / own)
                };
                Place {
                    x: middle - size.0 * scale * 0.5,
                    y: geometry.top * dpi,
                    scale,
                    size,
                }
            };
            // Music moves a few small things on it, many times a second: only they are drawn again.
            let parts: Vec<ScreenRect> = if paints {
                Vec::new()
            } else {
                let at = place(view);
                paint::moving(view, at.size, has_words)
                    .into_iter()
                    .filter_map(|part| {
                        let on = at.pixels(part).intersect(ClipRect::from_size(w, h));
                        let (wide, tall) = (on.x1 - on.x0, on.y1 - on.y0);
                        (!on.is_empty()).then(|| ScreenRect::new(on.x0, on.y0, wide, tall))
                    })
                    .collect()
            };
            let painter = &mut self.painter;
            let (mark, wide) = (self.island.mark(), self.island.between_pages());
            let mut paint = |pixels: &mut Vec<u32>, view: IslandView, at: Place, page: Page, on: ScreenRect| {
                let mut whole = Canvas::new(pixels, w, h);
                let (x0, y0, x1, y1) = (on.x, on.y, on.right(), on.bottom());
                let mut canvas = whole.with_clip(ClipRect { x0, y0, x1, y1 });
                let open = (&tabs[..], &prefs, pointer);
                painter.paint(&mut canvas, view, at, facts, ink, t, open, page);
            };
            if !paints {
                let (at, page) = (place(view), Page::rests(mark));
                for part in &parts {
                    clear(&mut drawn.overlay, w, *part);
                    paint(&mut drawn.overlay, view, at, page, *part);
                }
                drawn.shader.upload_parts(&drawn.overlay, &parts);
                upload = None;
            } else if let Some(slide) = self.island.sliding() {
                clear(&mut drawn.overlay, w, region);
                let pushed = IslandView::Open(slide.pushes);
                paint(&mut drawn.overlay, pushed, place(pushed), Page::goes(slide), region);
                paint(&mut drawn.overlay, view, place(view), Page::comes(slide, mark).on(wide), region);
            } else if let Some(parts) = fading {
                clear(&mut drawn.overlay, w, region);
                self.going.resize(drawn.overlay.len(), 0);
                let resized = parts.iter().any(|part| part.scale.is_some());
                for (part, drops) in parts.into_iter().zip([7.0, -9.0]) {
                    if part.much < 0.004 {
                        continue;
                    }
                    let Some(shrunk) = part.scale else {
                        let mut at = place(part.view);
                        // Of two as large as each other one drops out of its place, one into it.
                        at.y += if resized { 0.0 } else { (1.0 - part.much) * drops * dpi };
                        clear(&mut self.going, w, region);
                        paint(&mut self.going, part.view, at, Page::rests(mark), region);
                        add(&mut drawn.overlay, &self.going, part.much, w, region);
                        continue;
                    };
                    // Drawn as it is at rest, and then made as small as the island is.
                    let size = self.island.size_of(part.view);
                    let at = Place { x: middle - size.0 * scale * 0.5, size, ..place(part.view) };
                    if self.rests.replace((part.view, ink.light)) != Some((part.view, ink.light)) {
                        let whole = ScreenRect::new(0, 0, w as i32, h as i32);
                        self.resting.clear();
                        self.resting.resize(drawn.overlay.len(), 0);
                        paint(&mut self.resting, part.view, at, Page::rests(mark), whole);
                    }
                    let from = (middle, at.y + size.1 * scale * 0.5);
                    let to = (middle, (geometry.top + geometry.height * 0.5) * dpi);
                    let shrunk = Shrunk { scale: shrunk, from, to };
                    add_shrunk(&mut drawn.overlay, &self.resting, part.much, shrunk, w, region);
                }
            } else {
                clear(&mut drawn.overlay, w, region);
                paint(&mut drawn.overlay, view, place(view), Page::rests(mark).on(wide), region);
            }
            if drop[2] > 6.0 * dpi && self.island.companion().is_some() {
                let size = 2.0 * geometry.drop[2] / prefs.scale();
                let at = Place {
                    x: drop[0] - drop[2],
                    y: drop[1] - drop[2],
                    scale,
                    size: (size, size),
                };
                let mut canvas = Canvas::new(&mut drawn.overlay, w, h);
                self.painter.paint_drop(&mut canvas, at, facts, ink, t);
            }
        }
        // The larger it is, the further above everything.
        let shade = (geometry.height / 190.0).clamp(0.12, 1.0);
        let shoulder = geometry.shoulder * dpi;
        let mut material =
            MenuMaterial::island(body, shoulder, drop, dpi, theme, shade, !drawn.glass);
        if drawn.glass {
            material = material.with_text(words, theme);
        }
        let size = (drawn.rect.width, drawn.rect.height);
        let on = MenuMaterial::island_is_on(&body, shoulder, drop, dpi, size);
        drawn.shader.draw_only_on(on);
        if drawn.glass {
            let reads = material.island_reads(&body, shoulder, drop, dpi, size);
            drawn.shader.watch_only(reads);
        }
        let pixels = upload.map(|region| (&drawn.overlay[..], Some(region)));
        let moving = self.island.is_moving();
        if let Err(error) = drawn.shader.present_region(pixels, material, moving) {
            capture_log(&format!("island: not presented: {error}"));
            self.drawn = None;
            self.dirty = false;
            return;
        }
        self.dirty = words.moving;
        if !drawn.shown {
            drawn.shown = true;
            show_window(drawn.hwnd.0, true);
            DRAWN.store(drawn.hwnd.0.0 as isize, Ordering::Release);
            self.raise();
        }
        self.worn = None;
    }
}

/// How often it is listened for a song that has been silent for so long.
fn listens_every(silent_for: Duration) -> Duration {
    if silent_for < LONG_QUIET { QUIET_EVERY } else { LONG_QUIET_EVERY }
}

/// Whether what time it is can be seen on `view`.
fn has_clock(view: IslandView) -> bool {
    matches!(view, IslandView::Clock | IslandView::Open(_))
}

/// What of the window the island and its drop are on, in the window's pixels.
fn covered(window: ScreenRect, geometry: &IslandGeometry, dpi: f32) -> ScreenRect {
    let half = geometry.width * 0.5;
    let right = half.max(geometry.drop[0] + geometry.drop[2]);
    let bottom = (geometry.top + geometry.height).max(geometry.drop[1] + geometry.drop[2]);
    let middle = window.width as f32 * 0.5;
    let left = ((middle - half * dpi).floor() as i32 - 2).max(0);
    let right = ((middle + right * dpi).ceil() as i32 + 2).min(window.width);
    let bottom = ((bottom * dpi).ceil() as i32 + 2).min(window.height);
    ScreenRect::new(left, 0, (right - left).max(0), bottom.max(0))
}

fn union(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    if a.width <= 0 || a.height <= 0 {
        return b;
    }
    let (left, top) = (a.x.min(b.x), a.y.min(b.y));
    ScreenRect::new(left, top, a.right().max(b.right()) - left, a.bottom().max(b.bottom()) - top)
}

/// The rows of `region` in a picture `w` pixels wide.
fn rows(region: ScreenRect, w: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    (region.y..region.bottom()).map(move |y| {
        let start = y as usize * w + region.x as usize;
        start..start + region.width as usize
    })
}

fn clear(pixels: &mut [u32], w: usize, region: ScreenRect) {
    for row in rows(region, w) {
        pixels[row].fill(0);
    }
}

/// Where what plays is, from what the player says now and what it said before. It says so in steps
/// as coarse as it likes, and the words are not to go back and forth with them.
fn steady(before: Option<MediaTimeline>, said: MediaTimeline, now: Instant) -> MediaTimeline {
    let Some(before) = before.filter(|before| {
        before.playing && said.playing && (before.length - said.length).abs() < 1.0
    }) else {
        return said;
    };
    let strays = said.at(now) - before.at(now);
    if strays.abs() >= TIMELINE_STRAYS {
        return said;
    }
    MediaTimeline { at: before.at(now) + strays * 0.25, read: now, ..said }
}

/// Adds as `much` of one to the other, where the island is.
fn add(to: &mut [u32], of: &[u32], much: f32, w: usize, region: ScreenRect) {
    let much = (much * 256.0) as u32;
    for row in rows(region, w) {
        for (to, of) in to[row.clone()].iter_mut().zip(&of[row]) {
            if *of != 0 {
                let part = |shift: u32| {
                    let sum = ((*to >> shift) & 0xFF) + ((((*of >> shift) & 0xFF) * much) >> 8);
                    sum.min(255) << shift
                };
                *to = part(24) | part(16) | part(8) | part(0);
            }
        }
    }
}

/// How something is made smaller: the point `from` of it comes to be at `to`, in pixels.
#[derive(Clone, Copy)]
struct Shrunk {
    scale: f32,
    from: (f32, f32),
    to: (f32, f32),
}

/// `add` of something made smaller.
fn add_shrunk(to: &mut [u32], of: &[u32], much: f32, how: Shrunk, w: usize, region: ScreenRect) {
    if how.scale < 0.02 || w == 0 {
        return;
    }
    let tall = of.len() / w;
    let step = 1.0 / how.scale;
    // A pixel of it is made of those it covers, or the thin parts would flicker: each look at it
    // takes in more than one.
    let each = ((step * 0.75).ceil() as usize).clamp(1, 4);
    let weight = much / (each * each) as f32;
    let add_at = |sum: &mut [f32; 4], x: f32, y: f32| {
        let (left, top) = (x.floor(), y.floor());
        let (right_part, low_part) = (x - left, y - top);
        for (dy, part_y) in [(0, 1.0 - low_part), (1, low_part)] {
            for (dx, part_x) in [(0, 1.0 - right_part), (1, right_part)] {
                let (x, y) = (left as i32 + dx, top as i32 + dy);
                if x < 0 || y < 0 || x as usize >= w || y as usize >= tall {
                    continue;
                }
                let px = of[y as usize * w + x as usize];
                if px != 0 {
                    for (sum, part) in sum.iter_mut().zip(px.to_le_bytes()) {
                        *sum += f32::from(part) * part_x * part_y;
                    }
                }
            }
        }
    };
    for (y, row) in (region.y.max(0)..).zip(rows(region, w)) {
        for (x, px) in (region.x.max(0)..).zip(&mut to[row]) {
            let mut sum = [0.0; 4];
            for i in 0..each * each {
                let inside = |i: usize| (i as f32 + 0.5) / each as f32;
                let at = |pixel: i32, part: f32, from: f32, to: f32| {
                    from + (pixel as f32 + part - to) * step - 0.5
                };
                let from_x = at(x, inside(i % each), how.from.0, how.to.0);
                add_at(&mut sum, from_x, at(y, inside(i / each), how.from.1, how.to.1));
            }
            if sum[3] > 0.0 {
                let mut bytes = px.to_le_bytes();
                for (byte, sum) in bytes.iter_mut().zip(sum) {
                    *byte = (f32::from(*byte) + sum * weight + 0.5).min(255.0) as u8;
                }
                *px = u32::from_le_bytes(bytes);
            }
        }
    }
}

/// Where something dragged finds the island that is pressed in `r`.
fn catches(r: ScreenRect, dpi: f32) -> ScreenRect {
    let near = (CARRIED_NEAR * dpi) as i32;
    let wide = (r.width + 2 * near).max((FINDER.0 * dpi) as i32);
    ScreenRect::new(r.x + (r.width - wide) / 2, r.y, wide, r.height + near)
}

fn contains(r: ScreenRect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// One line of each of the last copied, the last one first.
fn clip_lines(feed: &ClipboardFeed, text: &TextEngine) -> Vec<String> {
    let line = |clip: ClipboardEntry| text.without_missing(&clip.preview, FontFace::Regular);
    feed.last(CLIPS).into_iter().map(line).collect()
}

/// A player may take its time to answer.
fn off_thread(name: &str, work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(work);
}

/// As the keys for it do, which whoever listens to them then follows.
fn turn_volume(notches: i32) {
    let key = if notches > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN };
    let press = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() },
        },
    };
    let once = [press(Default::default()), press(KEYEVENTF_KEYUP)];
    for _ in 0..notches.unsigned_abs().min(4) {
        // SAFETY: Two whole inputs.
        unsafe { SendInput(&once, size_of::<INPUT>() as i32) };
    }
}

fn run(
    commands: Receiver<Command>,
    sender: Sender<Command>,
    look: AlertLook,
    capture: Option<CaptureSource>,
    clipboard: Option<ClipboardFeed>,
    ready: mpsc::SyncSender<isize>,
    only_on: Option<MonitorMetrics>,
) {
    // Dragging a file out of the tray needs OLE, not only COM.
    let _ole = OleInitGuard::init();
    let off = ScreenRect::new(0, 0, 1, 1);
    let (Some(pressed), Some(ctx)) =
        (make_window(w!("Mako Island Input"), WS_EX_LAYERED, off), DCompContext::new())
    else {
        let _ = ready.send(0);
        return;
    };
    // SAFETY: This thread's own window: all but clear, it still takes the pointer.
    files::accept(pressed);
    let _taking = (!is_elevated()).then(|| Taking::start(pressed));
    let _ = unsafe { SetLayeredWindowAttributes(pressed, COLORREF(0), 1, LWA_ALPHA) };
    let window = pressed.0 as isize;
    PRESSED.store(window, Ordering::Release);
    let mut runtime = Runtime {
        island: Island::new(look.appearance.island),
        look: look.clone(),
        capture,
        clipboard,
        ctx,
        pressed: OwnWindow(pressed),
        pressed_rect: None,
        drawn: None,
        worn: None,
        painter: Painter { text: TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()) },
        going: Vec::new(),
        resting: Vec::new(),
        rests: None,
        facts: Facts::default(),
        media: None,
        timeline_asked: None,
        timeline_asks: 0,
        timeline_awaited: false,
        time_worker: None,
        hearing: Hearing::default(),
        quiet: false,
        told_player: None,
        finder: None,
        song: Song::default(),
        words_of: Song::default(),
        lyrics_moved: Instant::now(),
        lyric_wide: None,
        notices: None,
        drag_watch: None,
        drags: false,
        may_carry: None,
        carried: false,
        has_carrier: false,
        own: IslandHandle { commands: sender, window },
        calendar: crate::ecosystem::load_calendar_snapshot(),
        readings: None,
        display: only_on.unwrap_or_else(primary_monitor_metrics),
        hovered: None,
        pressed_target: None,
        system_lang: system_ui_language(),
        full_screen: None,
        started: Instant::now(),
        second: None,
        minute: None,
        level_until: None,
        was_open: false,
        dirty: true,
        lyrics_go_on: false,
        only_on,
    };
    runtime.set_look(look);
    let _ = ready.send(window);

    let frames = HighResTimer::new();
    let period = primary_refresh_period();
    let mut last = Instant::now();
    loop {
        let moving =
            runtime.island.is_moving() || runtime.dirty || runtime.facts.stats.glides();
        let frame =
            moving.then(|| frames.as_ref().and_then(|timer| timer.arm(period))).flatten();
        let wait = match (moving, frame.is_some()) {
            (true, true) => INFINITE,
            (true, false) => period.as_millis().max(1) as u32,
            _ => runtime.rest().map_or(INFINITE, |rest| rest.as_millis() as u32),
        };
        let handles: Vec<_> = frame.into_iter().collect();
        // SAFETY: Sleeps until a frame is due, something is heard or the time is up.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        let mut message = MSG::default();
        // SAFETY: This thread's own queue.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: As above.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        // What was slept through has passed before anything new begins.
        let now = Instant::now();
        runtime.island.step(now.duration_since(last).as_secs_f32());
        last = now;
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Look(look) => runtime.set_look(*look),
                Command::Event(event) => runtime.event(event),
                Command::Output(name) => {
                    if !name.is_empty() && name != runtime.facts.output {
                        runtime.facts.output = name;
                        runtime.hearing.forget();
                        runtime.tell(IslandNews::Output);
                    }
                }
                Command::Stats(stats) => {
                    // Only open: small it may be there all day, and is to rest.
                    let glides = runtime.island.view().is_open();
                    runtime.facts.stats.take(stats, now, glides);
                    runtime.dirty |= runtime.shows_system();
                }
                Command::Timeline(timeline) => {
                    runtime.timeline_awaited = false;
                    let before = runtime.facts.timeline.map(|(before, _)| before);
                    let now = Instant::now();
                    runtime.facts.timeline =
                        timeline.map(|said| (steady(before, said, now), now));
                    runtime.dirty |= runtime.draws_time();
                }
                Command::Media(media) => runtime.take_media(*media),
                Command::Lyrics(song, found) => runtime.take_lyrics(&song, found),
                Command::Notice(notice) => {
                    runtime.facts.notice = Some(*notice);
                    runtime.tell(IslandNews::Notice);
                }
                Command::Calendar => {
                    runtime.calendar = crate::ecosystem::load_calendar_snapshot();
                    runtime.look_at_calendar();
                }
                Command::Quit => {
                    PRESSED.store(0, Ordering::Release);
                    if let Some(feed) = &runtime.clipboard {
                        feed.on_copy(None);
                    }
                    return;
                }
            }
        }
        for heard in HEARD.take() {
            runtime.heard(heard);
        }
        runtime.tend(now);
        runtime.measure();
        runtime.place_pressed();
        runtime.draw_if_needed();
    }
}

impl Runtime {
    fn draw_if_needed(&mut self) {
        let island = &self.island;
        let moves = self.bars_move() || self.lyrics_go_on;
        if island.is_moving() || self.dirty || moves || island.is_gone() {
            self.draw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::IslandPreferences;

    fn at_rest(island: &mut Island) -> IslandGeometry {
        while island.step(1.0 / 60.0) {}
        island.geometry()
    }

    #[test]
    fn only_what_the_island_is_on_is_painted_and_where_it_was_is_cleared() {
        let window = ScreenRect::new(0, 0, 1280, 640);
        let mut island = Island::new(IslandPreferences { enabled: true, ..Default::default() });
        island.set_music(IslandMusic::Playing);
        let small = covered(window, &at_rest(&mut island), 2.0);
        island.set_timer(true);
        let beside = covered(window, &at_rest(&mut island), 2.0);
        assert!(beside.right() > small.right() + 60, "the drop beside it is painted too");
        island.open(IslandTab::Home);
        let open = covered(window, &at_rest(&mut island), 2.0);
        assert!(small.width * small.height * 12 < open.width * open.height);
        let both = union(small, open);
        assert!(both.width >= open.width && both.bottom() == open.bottom() && both.right() <= 1280);
        assert_eq!(union(ScreenRect::new(0, 0, 0, 0), small), small);

        let mut pixels = vec![7u32; 1280 * 640];
        clear(&mut pixels, 1280, small);
        let left = pixels.iter().filter(|px| **px == 7).count();
        assert_eq!(left, 1280 * 640 - (small.width * small.height) as usize);
    }

    #[test]
    fn one_view_gives_way_to_the_next_only_where_they_are() {
        let region = ScreenRect::new(1, 0, 2, 1);
        let mut both = vec![0; 4];
        add(&mut both, &[0xFF_FF_FF_FF; 4], 0.5, 4, region);
        add(&mut both, &[0, 0, 0xFF_00_00_00, 0], 0.5, 4, region);
        assert_eq!(both, [0, 0x7F_7F_7F_7F, 0xFE_7F_7F_7F, 0]);
    }

    #[test]
    fn what_is_made_smaller_keeps_its_middle_and_its_light_and_is_itself_at_full_size() {
        let (w, h) = (64usize, 40usize);
        let whole = ScreenRect::new(0, 0, w as i32, h as i32);
        let square: Vec<u32> = (0..w * h)
            .map(|i| if (20..44).contains(&(i % w)) && (8..32).contains(&(i / w)) { 0xFF_80_40_20 } else { 0 })
            .collect();
        let at = |scale, to| Shrunk { scale, from: (32.0, 20.0), to };
        let mut same = vec![0; w * h];
        add_shrunk(&mut same, &square, 1.0, at(1.0, (32.0, 20.0)), w, whole);
        assert_eq!(same, square);

        for scale in [0.5, 0.25] {
            let mut small = vec![0; w * h];
            add_shrunk(&mut small, &square, 1.0, at(scale, (32.0, 12.0)), w, whole);
            let light: f32 = small.iter().map(|px| (px >> 24) as f32 / 255.0).sum();
            let side = 24.0 * scale;
            assert!((light - side * side).abs() < 2.0, "{scale}: {light}");
            let lit = |x: usize, y: usize| small[y * w + x] >> 24;
            assert!(lit(31, 11) == 255 && lit(32, 12) == 255, "its middle");
            let reach = side as usize / 2 + 1;
            assert!(lit(32 + reach, 12) == 0 && lit(32, 12 + reach) == 0, "and no further");
        }
        let mut none = vec![0; w * h];
        add_shrunk(&mut none, &square, 1.0, at(0.0, (32.0, 20.0)), w, whole);
        assert!(none.iter().all(|px| *px == 0));
    }

    #[test]
    fn a_minute_is_drawn_only_where_there_is_a_clock_and_silence_listened_to_less_and_less() {
        for view in [IslandView::Small, IslandView::Away, IslandView::Music, IslandView::Timer] {
            assert!(!has_clock(view), "{view:?}");
        }
        for view in [IslandView::Clock, IslandView::Open(IslandTab::Home)] {
            assert!(has_clock(view), "{view:?}");
        }
        let secs = Duration::from_secs;
        assert_eq!(listens_every(secs(2)), QUIET_EVERY);
        assert_eq!(listens_every(secs(3600)), LONG_QUIET_EVERY);
    }

    #[test]
    fn where_the_pointer_is_is_heard_once_and_what_is_pressed_each_time() {
        HEARD.take();
        for x in 0..5 {
            hear(Heard::At(x, 1));
        }
        hear(Heard::Pressed(4, 1));
        hear(Heard::At(5, 1));
        hear(Heard::Drags(true));
        hear(Heard::Drags(false));
        let heard = HEARD.take();
        assert_eq!(
            heard,
            [
                Heard::At(4, 1),
                Heard::Pressed(4, 1),
                Heard::At(5, 1),
                Heard::Drags(true),
                Heard::Drags(false)
            ]
        );
    }

    #[test]
    fn the_words_do_not_go_back_and_forth_with_a_coarse_player() {
        let now = Instant::now();
        let later = now + Duration::from_secs(3);
        let line = |at, read, playing| MediaTimeline { at, length: 200.0, read, playing };
        let before = Some(line(10.0, now, true));
        assert_eq!(steady(None, line(12.0, later, true), later).at(later), 12.0);
        let near = steady(before, line(12.8, later, true), later).at(later);
        assert!((near - 12.95).abs() < 0.01, "a little of the way: {near}");
        assert_eq!(steady(before, line(90.0, later, true), later).at(later), 90.0, "moved");
        assert_eq!(steady(before, line(12.8, later, false), later).at(later), 12.8, "paused");
    }

    #[test]
    fn what_is_dragged_finds_the_island_a_little_around_it_and_a_hidden_one_at_the_edge() {
        let island = ScreenRect::new(900, 0, 88, 24);
        let around = catches(island, 1.0);
        assert!(contains(around, 944, 30) && contains(around, 870, 10), "{around:?}");
        assert!(!contains(around, 944, 40) && !contains(around, 820, 10), "{around:?}");
        assert_eq!(around.x + around.width / 2, 944, "as far on both sides");
        let hidden = catches(ScreenRect::new(849, 0, 190, 2), 1.0);
        assert!(contains(hidden, 944, 8) && !contains(hidden, 944, 20));
        let open = catches(ScreenRect::new(700, 0, 500, 248), 1.5);
        assert!(open.width == 536 && open.bottom() == 266);
    }
}
