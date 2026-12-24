//! Mako Calendar: its own process (`mako-calendar.exe`) in the window and compositor Settings
//! uses. It is the only writer of `%APPDATA%\MakoShell\calendar.json`; the shell reads that
//! file and keeps its own next to it.

mod alarms;
mod editor;
pub(crate) mod glyphs;
mod layout;
mod menus;
mod scene;
mod stopwatch;
mod timeline;
mod timers;
mod world;
mod year;
mod zones;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_chrome::{ChromeAction, ChromeAnimation, ChromeHitTarget, TrafficLightKind};
use mako_ui::Canvas;
use mako_ui::geom::{inflate, inset_rect};
use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::widgets::sidebar::SidebarMotion;
use mako_ui::widgets::text_field::FieldEvent;
use shell_core::app_menus::AppMenu;
use shell_core::calendar::cities::City;
use shell_core::calendar::{
    CalendarData, CalendarStrings, CalendarView, DEFAULT_CALENDAR_COLORS, Date, DateTime, ItemId,
    MINUTES_PER_DAY, MonthPage, Occurrence, Runtime, Section, TimeGrid, TimeOfDay, TimerState,
    Weekday, WorldClock, calendar_strings, day_agenda, marked_days, month_grid, store,
};
use shell_core::{
    Appearance, DockConfig, Language, MonitorMetrics, ScreenRect, UiStrings, ui_strings,
};
use shell_ipc::{
    CalendarMessage, FinderMessage, IpcError, default_dock_pipe_name, send_finder_message,
};
use shell_ports::{FontSourcePort, PortError, SystemFonts};
use shell_ui::RectF;

use mako_ui::motion::{SmoothScroller, spring_step as spring};
use mako_ui::widgets::chrome::NavButton;
use mako_ui::widgets::switch;

use mako_ui::text::FontFace;
use mako_ui::tokens::Typography;
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::glide::RectGlide;
use mako_ui::widgets::popup::{PopupList, Release as PopupRelease};
use mako_ui::widgets::segmented::PillGlide;
use mako_ui::widgets::text_field::FieldStyle;
use shell_core::calendar::alerts::ALARM_SOUNDS;
use crate::app_menus::Actions;
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, WinCursor,
    WinModifiers, standard_chrome_hit_test, vk, windows_apps_use_dark_theme,
};
use crate::dpi::pointer_monitor_metrics;
use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::CalendarIpcServer;
use crate::settings::{default_dock_config_path, dock_config_path};
use crate::system_status::LocalClockNow;
use crate::{all_monitors_metrics, system_prefers_24h_clock, system_ui_language};

use self::alarms::{AlarmEditor, AlarmField, AlarmHit};
use self::editor::{
    DeleteScope, Editor, EditorField, EditorOutcome, REPEAT_UNITS, alert_choices, default_start,
};
use self::layout::{
    CalendarPopup, ClockContent, Content, EditorHit, EditorLayout, Hit, Layout, MiniMonth, VIEWS,
    section_ready,
};
use self::scene::{
    ClockView, DragView, MiniSlide, Scene, ScrollView, Slide, TimeDrag, Toggle, View, ViewState,
    animates, button_key, card_shadow, card_veil,
};
use self::stopwatch::{LAP_H, StopwatchHit, has_current_lap};
use self::timeline::{SNAP_MINUTES, STRIP_LANES, scroll_to_minute};
use self::timers::{
    ComposerField, ComposerLayout, PRESETS, RING, RING_WIDTH, TimerAction, TimerComposer, TimerHit,
};
use self::world::{CityPicker, PickerOutcome, WorldHit, WorldNow};
use self::zones::ZoneOffset;

/// The Liquid Glass switch's springs: "all day" in the event editor, each alarm's, and the
/// alarm editor's snooze. One moves at a time.
type SwitchPhysics = switch::SwitchPhysics<Toggle>;
/// The sidebar's gliding pills, over the rows that open a section.
type SidebarPhysics = mako_ui::widgets::sidebar::SidebarPhysics<Section>;

const PRESENT_ATTEMPTS: u8 = 3;
/// The window's size when it has none remembered, in DIPs.
const DEFAULT_SIZE: (f32, f32) = (1040.0, 700.0);
/// How far the pointer travels, in DIPs, before a press on an event is a drag.
const DRAG_SLOP: f32 = 4.0;
/// What one wheel notch scrolls the agenda and the hours by, in DIPs.
const WHEEL_STEP: f32 = 48.0;
/// What an arrow key scrolls the hours by, in DIPs: an hour.
const HOUR_STEP: f32 = timeline::HOUR_H;
/// The hour the day and week views open on.
const FIRST_HOUR: i64 = 7;
const KEY_L: u16 = 0x4C;
const KEY_N: u16 = 0x4E;
const KEY_T: u16 = 0x54;
const KEY_1: u16 = 0x31;
/// Telling the Dock the data changed: how often and how long to wait while its pipe is busy.
const DOCK_RETRIES: u32 = 25;
const DOCK_RETRY_DELAY: Duration = Duration::from_millis(20);
/// The shortest wait for a running timer's next change, in milliseconds.
const LIVE_STEP_MS: u64 = 16;

/// `%APPDATA%\MakoShell\calendar.json`, the file the Calendar app writes.
pub fn default_calendar_data_path() -> PathBuf {
    default_dock_config_path().with_file_name(store::DATA_FILE)
}

/// `name` in the folder of the data file, when there is one to save to.
fn path_beside(data: &Option<PathBuf>, name: &str) -> Option<PathBuf> {
    data.as_ref().map(|path| path.with_file_name(name))
}

/// Milliseconds since the Unix epoch.
fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// Tells the Dock the data changed, so the shell arms its alarms again. One worker at a
/// time; saves made while it tells are told once more after it.
fn tell_dock() {
    static AGAIN: AtomicBool = AtomicBool::new(false);
    static TELLING: AtomicBool = AtomicBool::new(false);
    AGAIN.store(true, Ordering::SeqCst);
    if TELLING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = thread::Builder::new()
        .name("mako-calendar-dock".into())
        .spawn(|| {
            let pipe = default_dock_pipe_name();
            loop {
                while AGAIN.swap(false, Ordering::SeqCst) {
                    for _ in 0..DOCK_RETRIES {
                        match send_finder_message(&pipe, &FinderMessage::CalendarChanged) {
                            // 2 = no listening instance right now, 231 = all instances busy.
                            Err(IpcError::Io { source, .. })
                                if matches!(source.raw_os_error(), Some(2) | Some(231)) =>
                            {
                                thread::sleep(DOCK_RETRY_DELAY);
                            }
                            _ => break,
                        }
                    }
                }
                TELLING.store(false, Ordering::SeqCst);
                // A save between the last look and letting go: tell it too.
                if !AGAIN.load(Ordering::SeqCst) || TELLING.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
        });
    if spawned.is_err() {
        TELLING.store(false, Ordering::SeqCst);
    }
}

/// The local date and time of day.
fn clock() -> (Date, TimeOfDay) {
    let now = LocalClockNow::now();
    (
        Date::new(now.year, now.month, now.day),
        TimeOfDay::new(now.hour, now.minute),
    )
}

/// Where the window opens: where it was closed, if a monitor is still there; otherwise in
/// the middle of the primary monitor.
fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    primary: MonitorMetrics,
) -> ScreenRect {
    if let Some((x, y, width, height)) = stored {
        // Enough of the toolbar on some monitor to grab the window by.
        let reachable = work_areas.iter().any(|area| {
            let across = (x + width).min(area.x + area.width) - x.max(area.x);
            let down = (y + 48).min(area.y + area.height) - y.max(area.y);
            across >= 160 && down >= 24
        });
        if reachable && width >= 400 && height >= 300 {
            return ScreenRect::new(x, y, width, height);
        }
    }
    let area = primary.work_area;
    let width = ((DEFAULT_SIZE.0 * primary.dpi_scale).round() as i32).min(area.width - 20);
    let height = ((DEFAULT_SIZE.1 * primary.dpi_scale).round() as i32).min(area.height - 20);
    ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

/// What the app asks of the clock thread.
#[derive(Debug, Default)]
struct WatchState {
    stopped: bool,
    /// Wake every minute: the "now" line is on show.
    minutes: bool,
    /// Wake at this moment (milliseconds since the Unix epoch): a running timer's next second,
    /// or its ring's next step. The thread clears it once it woke the window for it.
    deadline_ms: Option<u64>,
}

type Watch = Arc<(Mutex<WatchState>, Condvar)>;

/// Wakes the window when the date changes, so "today" moves at midnight with the window
/// idle; every minute while the hours of today are on show, for the "now" line; and when a
/// running timer on show next changes. It looks again at least once an hour: the clock may be
/// set, the PC may sleep.
struct DayWatch {
    shared: Watch,
    thread: Option<JoinHandle<()>>,
}

impl DayWatch {
    fn start(wake: AppWakeHandle, shared: Watch) -> Self {
        shared.0.lock().unwrap().stopped = false;
        let watch = shared.clone();
        let thread = thread::Builder::new()
            .name("mako-calendar-day".into())
            .spawn(move || {
                let (lock, signal) = &*watch;
                let mut last = clock();
                let mut state = lock.lock().unwrap();
                while !state.stopped {
                    let now = LocalClockNow::now();
                    let elapsed = u64::from(now.hour) * 3600
                        + u64::from(now.minute) * 60
                        + u64::from(now.second);
                    let mut wait = if state.minutes {
                        Duration::from_millis((60 - u64::from(now.second.min(59))) * 1000 + 50)
                    } else {
                        Duration::from_secs((86_400 - elapsed.min(86_399)).min(3600) + 1)
                    };
                    if let Some(deadline) = state.deadline_ms {
                        let left = deadline.saturating_sub(unix_ms_now()).max(5);
                        wait = wait.min(Duration::from_millis(left));
                    }
                    state = signal.wait_timeout(state, wait).unwrap().0;
                    let (today, time) = clock();
                    let due = state
                        .deadline_ms
                        .is_some_and(|deadline| unix_ms_now() >= deadline);
                    if due {
                        state.deadline_ms = None;
                    }
                    if due || today != last.0 || (state.minutes && time != last.1) {
                        wake.wake();
                    }
                    last = (today, time);
                }
            })
            .ok();
        Self { shared, thread }
    }
}

impl Drop for DayWatch {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().stopped = true;
        self.shared.1.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The first day of the period a view shows around `day`.
fn period_start(view: CalendarView, day: Date, week_start: Weekday) -> Date {
    match view {
        CalendarView::Day => day,
        CalendarView::Week => day.start_of_week(week_start),
        CalendarView::Month => day.first_of_month(),
        CalendarView::Year => Date::new(day.year, 1, 1),
    }
}

/// How many days the period that starts on `start` has.
fn period_days(view: CalendarView, start: Date) -> i64 {
    match view {
        CalendarView::Day => 1,
        CalendarView::Week => 7,
        CalendarView::Month => start.add_months(1).to_days() - start.to_days(),
        CalendarView::Year => Date::new(start.year + 1, 1, 1).to_days() - start.to_days(),
    }
}

/// A view's place from the finest (the day) to the coarsest (the year).
fn view_rank(view: CalendarView) -> usize {
    VIEWS.iter().position(|&each| each == view).unwrap_or(0)
}

/// A moment rounded to the nearest step of a drag.
fn snap(at: DateTime) -> DateTime {
    let minutes = at.to_minutes();
    let step = SNAP_MINUTES;
    DateTime::from_minutes((minutes + step / 2).div_euclid(step) * step)
}

/// Runs the Calendar app on the calling thread until its window closes.
pub fn run_calendar_app() -> Result<(), PortError> {
    let appearance = DockConfig::load_or_create(&dock_config_path())
        .map(|config| config.appearance())
        .unwrap_or_default();
    let path = default_calendar_data_path();
    // A file that cannot be read is left alone: the app runs without saving over it.
    let (mut data, data_path) = match store::load::<CalendarData>(&path) {
        Ok(loaded) => {
            if let Some(bad) = &loaded.set_aside {
                eprintln!("the calendar file did not parse; kept as {}", bad.display());
            }
            (loaded.value, Some(path))
        }
        Err(err) => {
            eprintln!("reading the calendar: {err}");
            (CalendarData::default(), None)
        }
    };
    let lang = appearance.menu_bar.language.resolve(system_ui_language());
    let h24 = appearance
        .menu_bar
        .clock_24h
        .unwrap_or_else(system_prefers_24h_clock);
    let calendars = data.calendars.len();
    let defaults: Vec<(&str, u32)> = calendar_strings(lang)
        .default_calendars
        .into_iter()
        .zip(DEFAULT_CALENDAR_COLORS)
        .collect();
    data.ensure_calendars(&defaults);
    data.translate_default_calendars(lang);
    let new_file = data.calendars.len() != calendars;

    let work_areas: Vec<ScreenRect> = all_monitors_metrics()
        .iter()
        .map(|monitor| monitor.metrics.work_area)
        .collect();
    let rect = opening_rect(data.settings.window, &work_areas, pointer_monitor_metrics());
    let os_dark = windows_apps_use_dark_theme();
    let mut window = MakoAppWindow::create(&AppWindowConfig::calendar(
        rect,
        appearance.interface.dark(os_dark),
        true,
    ))?;
    let (tx, rx) = mpsc::channel();
    let mut app = CalendarApp::new(
        data,
        data_path,
        appearance,
        os_dark,
        (lang, h24),
        window.client_size_and_dpi(),
        clock,
        &Win32FontSource.load_ui_fonts(),
    );
    app.inbox = Some(rx);
    app.sounds = true;
    app.system_reduce_motion = system_prefers_reduced_motion();
    app.sync_reduced_motion();
    let runtime_path = path_beside(&app.data_path, store::RUNTIME_FILE);
    app.runtime = runtime_path
        .as_deref()
        .and_then(|path| store::peek::<Runtime>(path).ok())
        .unwrap_or_default();
    app.runtime_path = runtime_path;
    app.settle_timers();
    if new_file {
        app.save();
    }
    app.wallpaper
        .load(window.window_rect(), window.wake_handle());
    loop {
        let server = CalendarIpcServer::start(tx.clone(), window.wake_handle());
        let day_watch = DayWatch::start(window.wake_handle(), app.watch.clone());
        // A new window is drawn while hidden and shown by the event loop (with the opening
        // animation); it comes up focused.
        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.set_focused(opening || window.is_active());
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        drop(day_watch);
        drop(server);
        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            return Ok(());
        }
        // A lost compositor surface needs a new HWND to restore the normal redirection bitmap.
        let rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&AppWindowConfig::calendar(rect, app.host_dark, false))?;
        app.present_failures = 0;
        app.damage = Damage::Full;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Damage {
    #[default]
    Clean,
    Pane,
    Lights,
    /// The sidebar column (its pills glide).
    Sidebar,
    /// What a running stopwatch or timer changes: its readout, its ring.
    Live,
    Full,
}

impl Damage {
    fn mark(&mut self, next: Self) {
        *self = match (*self, next) {
            (Self::Clean, next) => next,
            (now, next) if now == next => now,
            // What runs is inside the pane.
            (Self::Live, Self::Pane) | (Self::Pane, Self::Live) => Self::Pane,
            _ => Self::Full,
        };
    }
}

/// The whole pixels that cover `rect`.
fn outer(rect: RectF) -> ScreenRect {
    let (x, y) = (rect.x.floor() as i32, rect.y.floor() as i32);
    ScreenRect::new(
        x,
        y,
        rect.right().ceil() as i32 - x,
        rect.bottom().ceil() as i32 - y,
    )
}

/// Up and down from card to card: the card after (or before) `at` among `rows`, staying
/// among them; the first (or the last) when none has the keyboard.
fn next_row(rows: &[ItemId], at: Option<ItemId>, down: bool) -> Option<ItemId> {
    let last = rows.len().checked_sub(1)?;
    let at = at.and_then(|id| rows.iter().position(|&row| row == id));
    let next = match (at, down) {
        (Some(i), true) => (i + 1).min(last),
        (Some(i), false) => i.saturating_sub(1),
        (None, true) => 0,
        (None, false) => last,
    };
    Some(rows[next])
}

/// Identifies each of the 7 scrollable lists in Calendar & Clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollKind {
    Hours,
    Agenda,
    Alarms,
    Timers,
    Laps,
    World,
    Picker,
}

impl ScrollKind {
    const ALL: [Self; 7] = [
        Self::Hours,
        Self::Agenda,
        Self::Alarms,
        Self::Timers,
        Self::Laps,
        Self::World,
        Self::Picker,
    ];
}

/// Critically-damped smooth scroll controllers and auto-fading overlay scrollbar state for all 7
/// scrollable Calendar & Clock lists.
#[derive(Default)]
struct CalendarScrollers {
    hours: SmoothScroller,
    agenda: SmoothScroller,
    alarms: SmoothScroller,
    timers: SmoothScroller,
    laps: SmoothScroller,
    world: SmoothScroller,
    picker: SmoothScroller,
    last_step: Option<Instant>,
}

impl CalendarScrollers {
    fn new(hours_offset: f32) -> Self {
        let mut scrollers = Self::default();
        scrollers.hours.set_bounds(hours_offset, 0.0);
        scrollers.hours.jump_to(hours_offset);
        scrollers
    }

    fn get(&self, kind: ScrollKind) -> &SmoothScroller {
        match kind {
            ScrollKind::Hours => &self.hours,
            ScrollKind::Agenda => &self.agenda,
            ScrollKind::Alarms => &self.alarms,
            ScrollKind::Timers => &self.timers,
            ScrollKind::Laps => &self.laps,
            ScrollKind::World => &self.world,
            ScrollKind::Picker => &self.picker,
        }
    }

    fn get_mut(&mut self, kind: ScrollKind) -> &mut SmoothScroller {
        match kind {
            ScrollKind::Hours => &mut self.hours,
            ScrollKind::Agenda => &mut self.agenda,
            ScrollKind::Alarms => &mut self.alarms,
            ScrollKind::Timers => &mut self.timers,
            ScrollKind::Laps => &mut self.laps,
            ScrollKind::World => &mut self.world,
            ScrollKind::Picker => &mut self.picker,
        }
    }

    fn is_animating(&self) -> bool {
        ScrollKind::ALL
            .iter()
            .any(|&kind| self.get(kind).is_animating())
    }

    fn view(&self) -> ScrollView {
        ScrollView {
            agenda: self.agenda.offset(),
            alarms: self.alarms.offset(),
            timers: self.timers.offset(),
            laps: self.laps.offset(),
            world: self.world.offset(),
            hours_alpha: self.hours.scrollbar_alpha,
            agenda_alpha: self.agenda.scrollbar_alpha,
            alarms_alpha: self.alarms.scrollbar_alpha,
            timers_alpha: self.timers.scrollbar_alpha,
            laps_alpha: self.laps.scrollbar_alpha,
            world_alpha: self.world.scrollbar_alpha,
            picker_alpha: self.picker.scrollbar_alpha,
        }
    }
}

/// What the pointer went down on, kept until it is let go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// A control, acted on when the button is let go over it.
    Control(Hit),
    /// An event on the month page: a click opens it, a drag moves it to another day.
    Chip {
        event: ItemId,
        start: DateTime,
        day: Date,
        x: f32,
        y: f32,
    },
    /// A text field of the editor: dragging selects.
    Text(EditorField),
    /// A text field of the alarm editor.
    AlarmText(AlarmField),
    /// A text field of the card that starts a timer.
    ComposerText(ComposerField),
    /// The city picker's search field.
    SearchText,
    /// The editor's switch: it can be dragged across.
    Switch,
    /// The open card between its controls, pressed at `(x, y)`: a drag moves it.
    Card { x: f32, y: f32 },
    /// A timed event among the hours: a click opens it, a drag moves it, or, by its lower
    /// edge, changes when it ends.
    Block {
        event: ItemId,
        start: DateTime,
        day: Date,
        x: f32,
        y: f32,
        resize: bool,
        /// Minutes from the occurrence's start to the moment under the pointer.
        grab: i64,
    },
}

/// What the window host is asked to do after a press or a release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PointerAsk {
    /// Keep getting the pointer while the button is down, outside the window too.
    capture: bool,
    release: bool,
    chrome: Option<ChromeAction>,
}

/// The month page that is leaving, and the spring that slides the new one in.
struct SlideState {
    layout: Layout,
    page: MonthPage,
    /// +1 when the new month is later (it comes in from the right), -1 when earlier.
    direction: f32,
    /// 0 = the old page in place, 1 = the new one.
    progress: f32,
    velocity: f32,
    last: Option<Instant>,
}

impl SlideState {
    const STIFFNESS: f32 = 380.0;

    /// Advances to `now`; `false` once the new page is in place.
    fn step(&mut self, now: Instant) -> bool {
        ease_to_one(
            &mut self.progress,
            &mut self.velocity,
            &mut self.last,
            now,
            Self::STIFFNESS,
        )
    }
}

/// Moves `progress` towards 1 on a critically damped spring (it arrives without swinging
/// past); `false` once it is there.
fn ease_to_one(
    progress: &mut f32,
    velocity: &mut f32,
    last: &mut Option<Instant>,
    now: Instant,
    stiffness: f32,
) -> bool {
    let dt = last.map_or(1.0 / 120.0, |last| {
        now.duration_since(last).as_secs_f32().min(0.05)
    });
    *last = Some(now);
    let mut left = dt;
    while left > 0.0 {
        let h = left.min(1.0 / 240.0);
        spring(progress, velocity, 1.0, stiffness, 1.0, h);
        left -= h;
    }
    (1.0 - *progress).abs() > 0.002 || velocity.abs() > 0.02
}

/// Part of the frame, in whole pixels: `x, y, width, height`.
type Region = (usize, usize, usize, usize);

/// The page of the view that was left, as it was drawn: it grows out of the part the new
/// view opens (or shrinks into where it sits in the new one) and fades.
struct ZoomState {
    /// The old page's pixels, premultiplied.
    pixels: Vec<u32>,
    /// Where they were.
    region: Region,
    /// Where the whole old page is once the zoom is over.
    target: RectF,
    progress: f32,
    velocity: f32,
    last: Option<Instant>,
}

impl ZoomState {
    const STIFFNESS: f32 = 300.0;

    fn step(&mut self, now: Instant) -> bool {
        ease_to_one(
            &mut self.progress,
            &mut self.velocity,
            &mut self.last,
            now,
            Self::STIFFNESS,
        )
    }

    fn region_rect(&self) -> RectF {
        let (x, y, w, h) = self.region;
        RectF::new(x as f32, y as f32, w as f32, h as f32)
    }

    /// Lays the old page over `frame` (`stride` pixels a row), inside `clip`.
    fn composite(&self, frame: &mut [u32], stride: usize, clip: ScreenRect) {
        let p = self.progress.clamp(0.0, 1.0);
        // It fades faster than it moves, so the new page is readable early.
        let alpha = ((1.0 - p) * (1.0 - p) * 256.0) as u32;
        if alpha == 0 {
            return;
        }
        let region = self.region_rect();
        let lerp = |a: f32, b: f32| a + (b - a) * p;
        let now = RectF::new(
            lerp(region.x, self.target.x),
            lerp(region.y, self.target.y),
            lerp(region.width, self.target.width).max(1.0),
            lerp(region.height, self.target.height).max(1.0),
        );
        let (rx, ry, rw, rh) = self.region;
        let x0 = (clip.x.max(0) as usize)
            .max(rx)
            .max(now.x.max(0.0) as usize);
        let y0 = (clip.y.max(0) as usize)
            .max(ry)
            .max(now.y.max(0.0) as usize);
        let x1 = ((clip.x + clip.width).max(0) as usize)
            .min(rx + rw)
            .min(now.right().ceil().max(0.0) as usize);
        let y1 = ((clip.y + clip.height).max(0) as usize)
            .min(ry + rh)
            .min(now.bottom().ceil().max(0.0) as usize);
        let (sx_scale, sy_scale) = (rw as f32 / now.width, rh as f32 / now.height);
        // The column each pixel takes its colour from, worked out once for every row.
        let columns: Vec<usize> = (x0..x1)
            .map(|x| (((x as f32 + 0.5 - now.x) * sx_scale) as usize).min(rw - 1))
            .collect();
        for y in y0..y1 {
            let sy = (((y as f32 + 0.5 - now.y) * sy_scale) as usize).min(rh - 1);
            let src_row = &self.pixels[sy * rw..(sy + 1) * rw];
            let row = &mut frame[y * stride + x0..y * stride + x1.max(x0)];
            for (dst, &sx) in row.iter_mut().zip(&columns) {
                *dst = over(src_row[sx], *dst, alpha);
            }
        }
    }
}

/// What [`CalendarApp::draw_frame`] draws, and where.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// The page into the base, without the editors' cards (one is on its way over it).
    Page,
    /// The page into the base, as it is.
    PageAndEditors,
    /// The open card being carried, over the frame.
    CarriedCard,
}

/// An editor's card of glass fading in as it grows a touch to its size, or fading out as it
/// closes, on a spring that does not swing past. It is carried as pixels (the card drawn once),
/// so the page under it is not drawn again while it moves.
struct CardPop {
    /// The card's pixels, premultiplied, clear outside its rounded corners; empty until the
    /// card is first drawn.
    pixels: Vec<u32>,
    /// Where the card is at rest, in whole pixels.
    region: Region,
    radius: f32,
    opening: bool,
    /// Its size while it fades out (a card closed before it had grown keeps its size).
    closing_size: f32,
    /// The veil the alarm editor lays over the pane, faded with the card.
    veil: Option<u32>,
    /// Whose shadows it casts (the alarm editor's or the event editor's), and in which theme.
    alarm: bool,
    dark: bool,
    scale: f32,
    /// The card over its own shadows, premultiplied, with `margin` pixels of shadow around
    /// it: laid in one pass each frame.
    sprite: Vec<u32>,
    margin: usize,
    /// 0 = not there, 1 = open.
    progress: f32,
    velocity: f32,
    last: Option<Instant>,
}

impl CardPop {
    /// Both ways it eases without swinging past; closing, it goes quicker.
    const OPEN_STIFFNESS: f32 = 400.0;
    const CLOSE_STIFFNESS: f32 = 640.0;
    /// How big it starts as it fades in.
    const START_SIZE: f32 = 0.96;

    fn new(card: RectF, radius: f32, opening: bool) -> Self {
        let (x0, y0) = (card.x.floor().max(0.0), card.y.floor().max(0.0));
        let (x1, y1) = (card.right().ceil().max(x0), card.bottom().ceil().max(y0));
        Self {
            pixels: Vec::new(),
            region: (
                x0 as usize,
                y0 as usize,
                (x1 - x0) as usize,
                (y1 - y0) as usize,
            ),
            radius,
            opening,
            closing_size: 1.0,
            veil: None,
            alarm: false,
            dark: false,
            scale: 1.0,
            sprite: Vec::new(),
            margin: 0,
            progress: if opening { 0.0 } else { 1.0 },
            velocity: 0.0,
            last: None,
        }
    }

    fn card(&self) -> RectF {
        let (x, y, w, h) = self.region;
        RectF::new(x as f32, y as f32, w as f32, h as f32)
    }

    fn screen_region(&self) -> ScreenRect {
        let (x, y, w, h) = self.region;
        ScreenRect::new(x as i32, y as i32, w as i32, h as i32)
    }

    /// Copies the card out of `frame` (`stride` pixels a row), clearing its corners.
    fn capture(&mut self, frame: &[u32], stride: usize) {
        let (x0, y0, w, h) = self.region;
        let card = self.card();
        self.pixels.clear();
        self.pixels.reserve(w * h);
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let px = frame.get(y * stride + x).copied().unwrap_or(0);
                let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, card, self.radius);
                self.pixels
                    .push(scale_premul(px, (0.5 - d).clamp(0.0, 1.0)));
            }
        }
        self.build_sprite();
    }

    /// Draws the card's shadows once, as they are at rest, and lays the card over them.
    fn build_sprite(&mut self) {
        let (_, _, w, h) = self.region;
        let m = (CARD_REACH * self.scale).ceil() as usize;
        let (sw, sh) = (w + 2 * m, h + 2 * m);
        let mut sprite = vec![0u32; sw * sh];
        {
            let mut canvas = Canvas::new(&mut sprite, sw, sh);
            let card = RectF::new(m as f32, m as f32, w as f32, h as f32);
            let (s, dark, alarm) = (self.scale, self.dark, self.alarm);
            card_shadow(&mut canvas, card, self.radius, s, dark, alarm, 1.0);
        }
        for (y, src) in self.pixels.chunks_exact(w.max(1)).enumerate().take(h) {
            let row = &mut sprite[(y + m) * sw + m..(y + m) * sw + m + w];
            for (dst, &px) in row.iter_mut().zip(src) {
                *dst = over(px, *dst, 256);
            }
        }
        (self.sprite, self.margin) = (sprite, m);
    }

    /// Advances to `now`; `false` once it is open, or gone.
    fn step(&mut self, now: Instant) -> bool {
        let dt = self.last.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.last = Some(now);
        let (target, stiffness) = if self.opening {
            (1.0, Self::OPEN_STIFFNESS)
        } else {
            (0.0, Self::CLOSE_STIFFNESS)
        };
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            spring(
                &mut self.progress,
                &mut self.velocity,
                target,
                stiffness,
                1.0,
                h,
            );
            left -= h;
        }
        (target - self.progress).abs() > 0.002 || self.velocity.abs() > 0.02
    }

    /// Where the card is drawn now, and how opaque. Opening, it fades in as it grows a touch
    /// to its size about its own centre; closing, it only fades.
    fn placed(&self) -> (RectF, f32) {
        let x = self.progress.clamp(0.0, 1.0);
        let k = self.size();
        let card = self.card();
        let (w, h) = ((card.width * k).max(1.0), (card.height * k).max(1.0));
        let rect = RectF::new(
            card.x + (card.width - w) * 0.5,
            card.y + (card.height - h) * 0.5,
            w,
            h,
        );
        (rect, x)
    }

    /// Its size now, against its size at rest.
    fn size(&self) -> f32 {
        if self.opening {
            Self::START_SIZE + (1.0 - Self::START_SIZE) * self.progress.clamp(0.0, 1.0)
        } else {
            self.closing_size
        }
    }

    /// What it covers now and at rest, with room for its shadow.
    fn bounds(&self, s: f32) -> RectF {
        inflate(union(self.card(), self.placed().0), CARD_REACH * s)
    }

    /// Lays the card over `frame`, `w` by `h`, inside `clip`: its veil first, then its
    /// shadows and itself, in one pass, scaled as it is.
    fn composite(&self, frame: &mut [u32], w: usize, h: usize, clip: ScreenRect, pane: RectF) {
        let (rect, alpha) = self.placed();
        if alpha <= 0.0 {
            return;
        }
        let clip_rect = RectF::new(
            clip.x as f32,
            clip.y as f32,
            clip.width as f32,
            clip.height as f32,
        );
        if let Some(veil) = self.veil {
            let shade = ((veil >> 24) as f32 * alpha).round() as u32;
            fill_shade(frame, w, h, intersect(pane, clip_rect), shade);
        }
        let (_, _, rw, rh) = self.region;
        let m = self.margin;
        let (sw, sh) = (rw + 2 * m, rh + 2 * m);
        if self.sprite.len() != sw * sh || rw == 0 || rh == 0 {
            return;
        }
        // The shadows grow and shrink with the card.
        let (kx, ky) = (rect.width / rw as f32, rect.height / rh as f32);
        let sprite = RectF::new(
            rect.x - m as f32 * kx,
            rect.y - m as f32 * ky,
            sw as f32 * kx,
            sh as f32 * ky,
        );
        let x0 = clip_rect.x.max(sprite.x.floor()).max(0.0) as usize;
        let y0 = clip_rect.y.max(sprite.y.floor()).max(0.0) as usize;
        let x1 = (clip_rect.right().min(sprite.right().ceil()).max(0.0) as usize).min(w);
        let y1 = (clip_rect.bottom().min(sprite.bottom().ceil()).max(0.0) as usize).min(h);
        let strength = (alpha * 256.0).round() as u32;
        // At its own size and on whole pixels (at rest, or carried), it is copied as it is.
        let exact = kx == 1.0 && ky == 1.0 && sprite.x.fract() == 0.0 && sprite.y.fract() == 0.0;
        // Where each column falls in the sprite, and how far between two of its pixels.
        let columns: Vec<(i64, u32)> = if exact {
            Vec::new()
        } else {
            (x0..x1)
                .map(|x| {
                    let fx = (x as f32 + 0.5 - sprite.x) / kx - 0.5;
                    let left = fx.floor();
                    (left as i64, ((fx - left) * 256.0) as u32)
                })
                .collect()
        };
        for y in y0..y1 {
            let row = &mut frame[y * w..(y + 1) * w];
            if exact {
                let sy = y as i64 - sprite.y as i64;
                if !(0..sh as i64).contains(&sy) {
                    continue;
                }
                let src = &self.sprite[sy as usize * sw..(sy as usize + 1) * sw];
                for (x, dst) in row.iter_mut().enumerate().take(x1).skip(x0) {
                    let sx = x as i64 - sprite.x as i64;
                    if let Some(&px) = usize::try_from(sx).ok().and_then(|sx| src.get(sx))
                        && px >> 24 != 0
                    {
                        *dst = over(px, *dst, strength);
                    }
                }
                continue;
            }
            // Between pixels: each takes the four around where it falls, mixed.
            let fy = (y as f32 + 0.5 - sprite.y) / ky - 0.5;
            let top = fy.floor();
            let (sy, ty) = (top as i64, ((fy - top) * 256.0) as u32);
            let line = |sy: i64| {
                usize::try_from(sy)
                    .ok()
                    .filter(|&sy| sy < sh)
                    .map(|sy| &self.sprite[sy * sw..(sy + 1) * sw])
            };
            let (upper, lower) = (line(sy), line(sy + 1));
            if upper.is_none() && lower.is_none() {
                continue;
            }
            let tap = |line: Option<&[u32]>, sx: i64| {
                line.zip(usize::try_from(sx).ok())
                    .and_then(|(line, sx)| line.get(sx).copied())
                    .unwrap_or(0)
            };
            for (dst, &(sx, tx)) in row[x0..x1.max(x0)].iter_mut().zip(&columns) {
                let top = mix_packed(tap(upper, sx), tap(upper, sx + 1), tx);
                let bottom = mix_packed(tap(lower, sx), tap(lower, sx + 1), tx);
                let px = mix_packed(top, bottom, ty);
                if px >> 24 != 0 {
                    *dst = over(px, *dst, strength);
                }
            }
        }
    }
}

/// What a fading part of the window was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FadeKind {
    /// The pane, after another section was chosen.
    Section,
    /// The agenda, after another day was selected.
    Agenda,
}

/// The small month that is leaving, and the spring that slides the new one in.
struct MiniSlideState {
    mini: MiniMonth,
    marks: Vec<(Date, u32)>,
    /// +1 when the new month is later (it comes in from the right), -1 when earlier.
    direction: f32,
    progress: f32,
    velocity: f32,
    last: Option<Instant>,
}

/// The small month's name and days, as laid out.
fn mini_bounds(mini: &MiniMonth) -> RectF {
    let last = mini.days[41].1;
    RectF::new(
        mini.days[0].1.x,
        mini.title.y,
        last.right() - mini.days[0].1.x,
        last.bottom() - mini.title.y,
    )
}

/// A part of the window as it was, fading out over what replaced it, on a spring.
struct Fade {
    kind: FadeKind,
    pixels: Vec<u32>,
    region: Region,
    progress: f32,
    velocity: f32,
    last: Option<Instant>,
}

impl Fade {
    const STIFFNESS: f32 = 420.0;

    fn step(&mut self, now: Instant) -> bool {
        ease_to_one(
            &mut self.progress,
            &mut self.velocity,
            &mut self.last,
            now,
            Self::STIFFNESS,
        )
    }

    fn rect(&self) -> RectF {
        let (x, y, w, h) = self.region;
        RectF::new(x as f32, y as f32, w as f32, h as f32)
    }

    /// Mixes the old pixels into `frame` (`stride` pixels a row) inside `clip`: a crossfade,
    /// so translucent glass stays as translucent as it is.
    fn composite(&self, frame: &mut [u32], stride: usize, clip: ScreenRect) {
        let p = self.progress.clamp(0.0, 1.0);
        let keep = (1.0 - p).powf(1.6);
        let (rx, ry, rw, rh) = self.region;
        if keep <= 0.004 || stride == 0 || self.pixels.len() != rw * rh {
            return;
        }
        let mix = (keep * 256.0).round() as u32;
        let rows = frame.len() / stride;
        let x0 = (clip.x.max(0) as usize).max(rx);
        let y0 = (clip.y.max(0) as usize).max(ry);
        let x1 = ((clip.x + clip.width).max(0) as usize)
            .min(rx + rw)
            .min(stride);
        let y1 = ((clip.y + clip.height).max(0) as usize)
            .min(ry + rh)
            .min(rows);
        for y in y0..y1 {
            let old = &self.pixels[(y - ry) * rw..(y - ry + 1) * rw];
            for x in x0..x1 {
                let dst = &mut frame[y * stride + x];
                *dst = mix_packed(*dst, old[x - rx], mix);
            }
        }
    }
}

/// What a frame draws afresh, and the part of the window it shows: that, and what moves over
/// the page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameDamage {
    show: ScreenRect,
    draw: Option<ScreenRect>,
}

/// `r` in whole pixels inside a window `w` by `h`; `None` when none of it is.
fn screen_rect(r: RectF, w: i32, h: i32) -> Option<ScreenRect> {
    let (x0, y0) = (
        (r.x.floor() as i32).clamp(0, w),
        (r.y.floor() as i32).clamp(0, h),
    );
    let (x1, y1) = (
        (r.right().ceil() as i32).clamp(0, w),
        (r.bottom().ceil() as i32).clamp(0, h),
    );
    (x1 > x0 && y1 > y0).then(|| ScreenRect::new(x0, y0, x1 - x0, y1 - y0))
}

/// The pixels of `rect` in `pixels` (`w` a row), row after row.
fn rows_of(pixels: &[u32], w: usize, rect: ScreenRect) -> Vec<u32> {
    let (x0, x1) = (
        rect.x.max(0) as usize,
        ((rect.x + rect.width).max(0) as usize).min(w),
    );
    let rows = pixels.len() / w.max(1);
    let (y0, y1) = (
        rect.y.max(0) as usize,
        ((rect.y + rect.height).max(0) as usize).min(rows),
    );
    let mut out = Vec::with_capacity(x1.saturating_sub(x0) * y1.saturating_sub(y0));
    for y in y0..y1 {
        out.extend_from_slice(&pixels[y * w + x0..y * w + x1.max(x0)]);
    }
    out
}

/// Puts back what `rows_of` took from `rect`.
fn put_rows(pixels: &mut [u32], w: usize, rect: ScreenRect, kept: &[u32]) {
    let (x0, x1) = (
        rect.x.max(0) as usize,
        ((rect.x + rect.width).max(0) as usize).min(w),
    );
    let width = x1.saturating_sub(x0);
    if width == 0 {
        return;
    }
    let y0 = rect.y.max(0) as usize;
    for (i, row) in kept.chunks_exact(width).enumerate() {
        let y = y0 + i;
        pixels[y * w + x0..y * w + x1].copy_from_slice(row);
    }
}

fn union_screen(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    ScreenRect::new(x0, y0, x1 - x0, y1 - y0)
}

/// The small month's selected-day circle on its day's `cell`.
fn mini_circle(cell: RectF, s: f32) -> RectF {
    let (cx, cy) = (cell.center_x().round(), cell.center_y().round());
    let r = (cell.width.min(cell.height) * 0.5 - s).floor().max(1.0);
    RectF::new(cx - r, cy - r, r * 2.0, r * 2.0)
}

/// Every channel of a premultiplied pixel times `by`.
fn scale_premul(px: u32, by: f32) -> u32 {
    if by >= 1.0 {
        return px;
    }
    [24u32, 16, 8, 0].iter().fold(0, |out, &shift| {
        out | (((((px >> shift) & 0xFF) as f32 * by).round() as u32) << shift)
    })
}

/// `from` and `to` (premultiplied) mixed by `t`/256, the four channels at once.
fn mix_packed(from: u32, to: u32, t: u32) -> u32 {
    let t = t.min(256);
    let keep = 256 - t;
    let rb = (((from & 0x00FF_00FF) * keep + (to & 0x00FF_00FF) * t) >> 8) & 0x00FF_00FF;
    let ag = (((from >> 8) & 0x00FF_00FF) * keep + ((to >> 8) & 0x00FF_00FF) * t) & 0xFF00_FF00;
    rb | ag
}

/// Two channels held 16 bits apart, each held to 255.
fn saturate_lanes(v: u32) -> u32 {
    (v | (((v & 0x0100_0100) >> 8) * 0xFF)) & 0x00FF_00FF
}

/// Darkens `rect` of `frame` (`w` by `h`), as black at `shade`/255 laid over it.
fn fill_shade(frame: &mut [u32], w: usize, h: usize, rect: RectF, shade: u32) {
    if shade == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let x0 = (rect.x.floor().max(0.0) as usize).min(w);
    let x1 = (rect.right().ceil().max(0.0) as usize).clamp(x0, w);
    let y0 = (rect.y.floor().max(0.0) as usize).min(h);
    let y1 = (rect.bottom().ceil().max(0.0) as usize).clamp(y0, h);
    let black = shade.min(255) << 24;
    for y in y0..y1 {
        for px in &mut frame[y * w + x0..y * w + x1] {
            *px = over(black, *px, 256);
        }
    }
}

/// The part `a` and `b` share; empty (no width or height) when they do not meet.
fn rect_f(rect: ScreenRect) -> RectF {
    RectF::new(
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    )
}

/// How far around an open card its shadow reaches, in DIPs.
const CARD_REACH: f32 = 52.0;

fn intersect(a: RectF, b: RectF) -> RectF {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    RectF::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0.0),
        (a.bottom().min(b.bottom()) - y).max(0.0),
    )
}

/// Whether `hit` is a button that bounces as it turns something on or off: a day of the alarm
/// editor, a calendar's box, the stopwatch's Start and Stop, a timer's Start and Pause.
fn bounces(hit: Hit) -> bool {
    matches!(
        hit,
        Hit::Alarm(AlarmHit::Field(AlarmField::Day(_)))
            | Hit::CalendarToggle(_)
            | Hit::Stopwatch(StopwatchHit::Right)
            | Hit::Timer(TimerHit::Primary(_))
    )
}

/// The smallest rectangle holding both.
fn union(a: RectF, b: RectF) -> RectF {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    RectF::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

/// `src` (premultiplied) at `alpha`/256 over `dst`, the four channels at once.
fn over(src: u32, dst: u32, alpha: u32) -> u32 {
    let alpha = alpha.min(256);
    let (mut s_rb, mut s_ag) = (src & 0x00FF_00FF, (src >> 8) & 0x00FF_00FF);
    if alpha < 256 {
        s_rb = ((s_rb * alpha) >> 8) & 0x00FF_00FF;
        s_ag = ((s_ag * alpha) >> 8) & 0x00FF_00FF;
    }
    // What of `dst` shows through: all of it under a clear pixel.
    let keep = 256 - (s_ag >> 16);
    let d_rb = (((dst & 0x00FF_00FF) * keep) >> 8) & 0x00FF_00FF;
    let d_ag = ((((dst >> 8) & 0x00FF_00FF) * keep) >> 8) & 0x00FF_00FF;
    saturate_lanes(s_rb + d_rb) | (saturate_lanes(s_ag + d_ag) << 8)
}

struct OpenEditor {
    editor: Editor,
    /// The day its card points at.
    anchor: Date,
}

/// How the editor is closed.
enum Close {
    Save,
    Discard,
    Delete(DeleteScope),
}

struct CalendarApp {
    inbox: Option<Receiver<CalendarMessage>>,
    /// Where the data is saved; `None` keeps it in memory only.
    data_path: Option<PathBuf>,
    data: CalendarData,
    /// The local date and time: the system's, or a fixed one in a test.
    clock: fn() -> (Date, TimeOfDay),
    scene: Scene,
    state: ViewState,
    lang: Language,
    strings: &'static CalendarStrings,
    ui: &'static UiStrings,
    section: Section,
    /// First day of the period on show: the day, the week's first day, the month's or the
    /// year's.
    period: Date,
    /// First day of the sidebar's small month.
    mini: Date,
    page: MonthPage,
    /// The week or the day by the hour, in those views.
    grid: Option<TimeGrid>,
    /// Days of the year on show that have events, in the year view.
    year_marks: Vec<(Date, u32)>,
    /// The selected day's events.
    agenda: Vec<Occurrence>,
    /// Days of the small month that have events.
    marks: Vec<(Date, u32)>,
    /// Critically-damped smooth scroll controllers for all 7 scrollable lists.
    scrollers: CalendarScrollers,
    layout: Layout,
    size: (u32, u32, f32),
    frame: Vec<u32>,
    damage: Damage,
    present_failures: u8,
    editor: Option<OpenEditor>,
    slide: Option<SlideState>,
    zoom: Option<ZoomState>,
    press: Option<Press>,
    /// What the last press was on: a double click counts only on the same thing.
    last_press: Option<Hit>,
    pointer: Option<(f32, f32)>,
    /// Wheel travel not yet spent on turning the month.
    wheel: f32,
    /// Springs behind the traffic lights (the Finder's hover, press and focus motion).
    lights_anim: ChromeAnimation,
    lights_tick: Option<Instant>,
    host_dark: bool,
    maximized: bool,
    closing: bool,
    /// What the rows of its menus on the menu bar do.
    menu_actions: Actions<menus::MenuAction>,
    switch: SwitchPhysics,
    sidebar: SidebarPhysics,
    /// The springs of the buttons: their light under the pointer, their swell when pressed.
    buttons: ButtonPhysics<Hit>,
    /// The view switcher's selection pill.
    pill: PillGlide<CalendarView>,
    /// Part of the window to repaint besides `damage`: what moving buttons cover.
    area: Option<RectF>,
    /// An editor's card growing open or shrinking shut.
    card_pop: Option<CardPop>,
    /// The event editor's card carried under the pointer, by where it rested when picked up.
    /// It is drawn afresh over the page at each step, so its glass shows what it is over.
    card_drag: Option<RectF>,
    /// Where the open card was carried to by hand, in DIPs from the window's corner: it stays
    /// there while it is open.
    card_at: Option<(f32, f32)>,
    /// The page as drawn, under what moves over it (a card on its way, a fade, a zoom): those
    /// are laid over a copy of it, so the page is not drawn again while they move.
    base: Vec<u32>,
    /// Part of the window where only what moves over the page changed.
    overlay: Option<RectF>,
    /// The selected day's tile on the month, and its circle on the small month.
    selection: RectGlide<Date>,
    mini_selection: RectGlide<Date>,
    /// Parts of the window as they were, fading out over what replaced them.
    fades: Vec<Fade>,
    /// The small month turned away from, sliding out.
    mini_slide: Option<MiniSlideState>,
    wallpaper: WallpaperProbe,
    clipboard: SystemClipboard,
    /// What the clock thread is asked for, and what it was last asked.
    watch: Watch,
    minute_ticks: bool,
    /// The alarm editor, in the Alarms section.
    alarm_editor: Option<AlarmEditor>,
    /// What the shell rang (`calendar-runtime.json`): one-time alarms that rang are off.
    runtime: Runtime,
    runtime_path: Option<PathBuf>,
    /// Whether choosing an alarm's sound plays it (never in tests).
    sounds: bool,
    /// Milliseconds since the Unix epoch: the system's, or a chosen moment in a test.
    now_ms: fn() -> u64,
    /// A time zone's offset from UTC: Windows', or a fixed table in a test.
    zones: ZoneOffset,
    /// The card that starts a timer.
    composer: TimerComposer,
    /// The card that finds a city to add, while it is open.
    picker: Option<CityPicker>,
    /// Open pop-up choice list anchored over a chooser button inside an editor card.
    popup: Option<PopupList<CalendarPopup>>,
    /// OS reduced-motion preference (`SPI_GETCLIENTAREAANIMATION`); kept `false` in unit tests so
    /// spring tests remain deterministic regardless of the host's desktop setting.
    system_reduce_motion: bool,
}

fn in_sidebar(hit: Option<Hit>) -> bool {
    matches!(
        hit,
        Some(
            Hit::Section(_)
                | Hit::MiniPrev
                | Hit::MiniNext
                | Hit::MiniDay(_)
                | Hit::CalendarToggle(_)
        )
    )
}

impl CalendarApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        data: CalendarData,
        data_path: Option<PathBuf>,
        appearance: Appearance,
        os_dark: bool,
        (lang, h24): (Language, bool),
        size: (u32, u32, f32),
        clock: fn() -> (Date, TimeOfDay),
        fonts: &SystemFonts,
    ) -> Self {
        let (today, now) = clock();
        let mut state = ViewState::new(appearance, os_dark, today);
        state.h24 = h24;
        state.now = now;
        state.week_start = data.settings.week_start.unwrap_or(Weekday::Sunday);
        state.view = data.settings.view;
        let month = today.first_of_month();
        let page = MonthPage::new(&data, month, state.week_start, 0);
        let layout = Layout::new(
            size.0,
            size.1,
            size.2,
            Section::Calendar,
            &Content {
                view: CalendarView::Month,
                page: &page,
                grid: None,
                hours_scroll: 0.0,
                year: today.year,
                year_marks: &[],
                mini: month,
                week_start: state.week_start,
                calendars: &data.calendars,
                agenda: &[],
                agenda_scroll: 0.0,
                editor: None,
                alarms: &[],
                alarms_scroll: 0.0,
                alarm_editor: None,
                card_at: None,
                clocks: ClockContent::default(),
            },
        );
        let period = period_start(state.view, today, state.week_start);
        let composer = TimerComposer::for_data(&data);
        let mut app = Self {
            inbox: None,
            data_path,
            data,
            clock,
            scene: Scene::new(fonts),
            lights_anim: ChromeAnimation::from_state(&state.lights.state),
            host_dark: state.dark(),
            maximized: false,
            state,
            lang,
            strings: calendar_strings(lang),
            ui: ui_strings(lang),
            section: Section::Calendar,
            period,
            mini: month,
            page,
            grid: None,
            year_marks: Vec::new(),
            agenda: Vec::new(),
            marks: Vec::new(),
            scrollers: CalendarScrollers::new(scroll_to_minute(FIRST_HOUR * 60)),
            layout,
            size,
            frame: Vec::new(),
            damage: Damage::Full,
            present_failures: 0,
            editor: None,
            slide: None,
            zoom: None,
            press: None,
            last_press: None,
            pointer: None,
            wheel: 0.0,
            lights_tick: None,
            closing: false,
            menu_actions: Actions::default(),
            switch: SwitchPhysics::default(),
            sidebar: SidebarPhysics::default(),
            buttons: ButtonPhysics::default(),
            pill: PillGlide::default(),
            area: None,
            card_pop: None,
            card_drag: None,
            card_at: None,
            base: Vec::new(),
            overlay: None,
            selection: RectGlide::default(),
            mini_selection: RectGlide::default(),
            fades: Vec::new(),
            mini_slide: None,
            wallpaper: WallpaperProbe::default(),
            clipboard: SystemClipboard,
            watch: Arc::new((Mutex::new(WatchState::default()), Condvar::new())),
            minute_ticks: false,
            alarm_editor: None,
            runtime: Runtime::default(),
            runtime_path: None,
            sounds: false,
            now_ms: unix_ms_now,
            zones: zones::zone_offset,
            composer,
            picker: None,
            popup: None,
            system_reduce_motion: false,
        };
        app.sync_reduced_motion();
        app.refresh();
        app
    }

    fn reduced_motion(&self) -> bool {
        self.state.appearance.reduce_motion || self.system_reduce_motion
    }

    fn sync_reduced_motion(&mut self) {
        let reduced = self.reduced_motion();
        self.switch.set_reduced_motion(reduced);
        self.sidebar.set_reduced_motion(reduced);
        self.buttons.set_reduced_motion(reduced);
        self.pill.set_reduced_motion(reduced);
        self.selection.set_reduced_motion(reduced);
        self.mini_selection.set_reduced_motion(reduced);
        self.lights_anim.set_reduced_motion(reduced);
        for kind in ScrollKind::ALL {
            self.scrollers.get_mut(kind).set_reduced_motion(reduced);
        }
        if let Some(list) = self.popup.as_mut() {
            list.set_reduced_motion(reduced);
            if list.is_gone() {
                self.popup = None;
            }
        }
        if reduced {
            self.slide = None;
            self.mini_slide = None;
            self.zoom = None;
            self.card_pop = None;
            self.fades.clear();
            self.lights_anim = ChromeAnimation::from_state(&self.state.lights.state);
            self.state.lights.anim = self.lights_anim.snapshot();
            self.lights_tick = None;
            self.state.switch_motion = self.switch.motion();
            self.sidebar.snap(&self.layout);
            let _ = self.sidebar.step(Instant::now(), &self.layout);
            self.state.sidebar = self.sidebar.motion();
            if !self.scrollers.is_animating() {
                self.scrollers.last_step = None;
            }
        }
    }

    fn save(&mut self) {
        let Some(path) = &self.data_path else {
            return;
        };
        let _lock = crate::ecosystem::CalendarDataLock::acquire();
        match store::save(path, &self.data) {
            Ok(()) => tell_dock(),
            Err(err) => eprintln!("saving the calendar: {err}"),
        }
    }

    /// Reads again what the shell rang, after it said it changed.
    fn reload_runtime(&mut self) {
        let Some(path) = &self.runtime_path else {
            return;
        };
        if let Ok(runtime) = store::peek::<Runtime>(path)
            && runtime != self.runtime
        {
            self.runtime = runtime;
            if self.section == Section::Alarms {
                self.damage.mark(Damage::Pane);
            }
            self.settle_timers();
        }
    }

    /// Timers the shell rang go back to their whole duration, ready to start again.
    fn settle_timers(&mut self) {
        let mut settled = false;
        for timer in &mut self.data.timers {
            if let TimerState::Running { ends_at_ms } = timer.state
                && self.runtime.timers_done.get(&timer.id) == Some(&ends_at_ms)
            {
                timer.reset();
                settled = true;
            }
        }
        if settled {
            self.save();
            if self.section == Section::Timer {
                self.damage.mark(Damage::Pane);
            }
        }
    }

    /// "Repeat" on a timer's banner: the timer runs again from the start.
    fn restart_timer(&mut self, timer: ItemId) {
        if let Some(stored) = self
            .data
            .timers
            .iter_mut()
            .find(|stored| stored.id == timer)
        {
            stored.reset();
            stored.start((self.now_ms)());
            self.save();
            self.damage.mark(Damage::Pane);
        }
    }

    /// Now, to the minute.
    fn now(&self) -> DateTime {
        DateTime {
            date: self.state.today,
            time: self.state.now,
        }
    }

    fn open_alarm_editor(&mut self, editor: AlarmEditor) {
        self.switch = SwitchPhysics::default();
        self.state.switch_motion = None;
        self.popup = None;
        self.state.keyboard_focus = None;
        self.press = None;
        self.alarm_editor = Some(editor);
        self.card_at = None;
        self.update_layout();
        self.damage = Damage::Full;
        if let Some(card) = self.open_card() {
            self.begin_pop(card, true);
        }
    }

    /// Starts the card that is there (`card`, laid out) fading in, or out. A card closing
    /// before it was fully open keeps the pixels it was carried by, and its size, and fades
    /// out from where it was.
    fn begin_pop(&mut self, card: RectF, opening: bool) {
        if self.reduced_motion() {
            self.card_pop = None;
            return;
        }
        let dark = self.state.dark();
        let s = self.layout.scale;
        let sheet = matches!(self.section, Section::Alarms | Section::WorldClock);
        let radius = (if sheet { 18.0 } else { 16.0 } * s).round();
        let mut pop = match self.card_pop.take() {
            Some(mut pop) if !opening && !pop.pixels.is_empty() => {
                pop.closing_size = pop.size();
                pop.opening = false;
                pop
            }
            _ => {
                let mut pop = CardPop::new(card, radius, opening);
                (pop.alarm, pop.dark, pop.scale) = (sheet, dark, s);
                if !opening {
                    // The card as it is on screen now.
                    let (w, h, _) = self.size;
                    if self.frame.len() != (w * h) as usize {
                        return;
                    }
                    pop.capture(&self.frame, w as usize);
                }
                pop
            }
        };
        pop.veil = sheet.then_some(card_veil(dark));
        (pop.alarm, pop.dark, pop.scale) = (sheet, dark, s);
        let bounds = pop.bounds(s);
        self.card_pop = Some(pop);
        if sheet {
            self.damage.mark(Damage::Pane);
        } else {
            self.damage_area(bounds);
        }
    }

    fn new_alarm(&mut self) {
        self.refresh_today();
        let editor = AlarmEditor::new_alarm(self.state.now, self.state.week_start, self.state.h24);
        self.open_alarm_editor(editor);
    }

    fn open_alarm(&mut self, id: ItemId) {
        let Some(alarm) = self.data.alarm(id) else {
            return;
        };
        let editor = AlarmEditor::for_alarm(alarm, self.state.week_start, self.state.h24);
        self.open_alarm_editor(editor);
    }

    /// An alarm's switch: on arms it from now (a one-time alarm rings once more).
    fn toggle_alarm(&mut self, id: ItemId) {
        self.refresh_today();
        let now = self.now();
        let was = self
            .data
            .alarm(id)
            .is_some_and(|alarm| alarm.is_active(&self.runtime));
        let Some(alarm) = self.data.alarms.iter_mut().find(|alarm| alarm.id == id) else {
            return;
        };
        if was {
            alarm.enabled = false;
        } else {
            alarm.enabled = true;
            alarm.armed_at = now;
        }
        self.switch.begin(Toggle::Alarm(id), was);
        self.save();
        self.damage.mark(Damage::Pane);
    }

    fn delete_alarm(&mut self, id: ItemId) {
        self.data.alarms.retain(|alarm| alarm.id != id);
        self.state.keyboard_focus = None;
        self.save();
        self.update_layout();
        self.damage = Damage::Full;
    }

    fn close_alarm_editor(&mut self, how: Close) {
        let Some(card) = self.open_card().filter(|_| self.alarm_editor.is_some()) else {
            return;
        };
        self.drop_card();
        self.begin_pop(card, false);
        let Some(editor) = self.alarm_editor.take() else {
            return;
        };
        if self.sounds {
            crate::alerts::hush();
        }
        self.switch = SwitchPhysics::default();
        self.state.switch_motion = None;
        self.popup = None;
        self.press = None;
        self.refresh_today();
        let now = self.now();
        let changed = match how {
            Close::Save => {
                let id = editor.apply(&mut self.data, now);
                // The keyboard stays on what was edited.
                if self.state.keyboard_focus.is_some() {
                    self.state.keyboard_focus = Some(Hit::Alarm(AlarmHit::Row(id)));
                }
                true
            }
            Close::Discard => false,
            Close::Delete(_) => editor.delete(&mut self.data),
        };
        if changed {
            self.save();
        }
        self.update_layout();
        self.damage = Damage::Full;
    }

    /// A click outside the alarm editor: what was changed is kept (and so switched on); an
    /// alarm nothing was changed in stays as it was, and a new one is not made.
    fn dismiss_alarm_editor(&mut self) {
        let Some(editor) = self.alarm_editor.as_mut() else {
            return;
        };
        editor.commit();
        let keep = editor.touched;
        self.close_alarm_editor(if keep { Close::Save } else { Close::Discard });
    }

    fn alarm_outcome(&mut self, outcome: EditorOutcome) {
        match outcome {
            EditorOutcome::Kept => {}
            EditorOutcome::Redraw => {
                let card = self.open_card();
                self.update_layout();
                self.repaint_card(card);
            }
            EditorOutcome::Save => self.close_alarm_editor(Close::Save),
            EditorOutcome::Cancel => self.close_alarm_editor(Close::Discard),
            EditorOutcome::Delete(scope) => self.close_alarm_editor(Close::Delete(scope)),
        }
    }

    /// Runs `act` on the alarm editor; the snooze switch slides when it changed, and a new
    /// sound is heard.
    fn with_alarm_editor(
        &mut self,
        act: impl FnOnce(&mut AlarmEditor, &mut SystemClipboard) -> EditorOutcome,
    ) {
        let Some(editor) = self.alarm_editor.as_mut() else {
            return;
        };
        let (snooze, sound) = (editor.snooze, editor.sound);
        let outcome = act(editor, &mut self.clipboard);
        if editor.snooze != snooze {
            self.switch.begin(Toggle::Snooze, snooze);
        }
        if editor.sound != sound && self.sounds {
            crate::alerts::preview(editor.sound);
        }
        self.alarm_outcome(outcome);
    }

    /// The character of a text field of the alarm editor nearest to `x`.
    fn alarm_field_index(&mut self, field: AlarmField, x: f32) -> Option<usize> {
        let s = self.layout.scale;
        let card = self.layout.alarms.as_ref()?.editor.as_ref()?;
        let style = Scene::alarm_field_style(field, &Scene::palette(&self.state), s);
        let text = self.alarm_editor.as_ref()?.text_field(field)?;
        let rect = self
            .scene
            .alarm_text_rect(field, card.field(field)?, text.text(), &style, s);
        Some(text.index_at(self.scene.text(), rect, x, &style))
    }

    /// A press on the alarm editor's card; returns whether the pointer is to be captured.
    fn alarm_editor_pressed(
        &mut self,
        target: AlarmHit,
        x: f32,
        mods: WinModifiers,
        double: bool,
    ) -> bool {
        let field = match target {
            AlarmHit::Field(field) => field,
            _ => return false,
        };
        if field == AlarmField::Sound {
            if let Some(editor) = self.alarm_editor.as_mut() {
                editor.focus_on(field);
            }
            self.open_popup(CalendarPopup::Sound, Some((x, self.pointer.map_or(0.0, |p| p.1))));
            return true;
        }
        let index = self.alarm_field_index(field, x);
        let Some(editor) = self.alarm_editor.as_mut() else {
            return false;
        };
        editor.focus_on(field);
        let capture = if let Some(text) = editor.text_field_mut(field) {
            match index {
                Some(index) if double => text.select_word(index),
                Some(index) => {
                    text.move_to(index, mods.shift);
                }
                None => {}
            }
            self.press = Some(Press::AlarmText(field));
            true
        } else if field == AlarmField::Snooze {
            let on = editor.snooze;
            self.switch.press(Toggle::Snooze, on, Some(x));
            self.press = Some(Press::Switch);
            true
        } else {
            self.state.pressed = Some(Hit::Alarm(target));
            self.press = Some(Press::Control(Hit::Alarm(target)));
            false
        };
        let card = self.open_card();
        self.update_layout();
        self.repaint_card(card);
        capture
    }

    /// Scrolls the alarms just enough to show `rect`.
    fn reveal_alarm(&mut self, rect: Option<RectF>) {
        let (Some(rect), Some(alarms)) = (rect, self.layout.alarms.as_ref()) else {
            return;
        };
        let current = self.scrollers.alarms.offset();
        let target = alarms.scroll_showing(rect, current, self.layout.scale);
        self.scroll_to_kind(ScrollKind::Alarms, target);
    }

    /// Rebuilds what is on show from the data: the page's events, the day's agenda, the small
    /// month's dots, and where it all is.
    fn refresh(&mut self) {
        let (w, h, scale) = self.size;
        let first = self.state.week_start;
        let lanes = Layout::month_lanes(w, h, scale);
        self.page = MonthPage::new(&self.data, self.period.first_of_month(), first, lanes);
        self.grid = match self.state.view {
            CalendarView::Week => Some(TimeGrid::new(&self.data, self.period, 7, STRIP_LANES)),
            CalendarView::Day => Some(TimeGrid::new(&self.data, self.period, 1, STRIP_LANES)),
            _ => None,
        };
        self.year_marks = if self.state.view == CalendarView::Year {
            let first = Date::new(self.period.year, 1, 1);
            marked_days(&self.data, first, Date::new(first.year + 1, 1, 1))
        } else {
            Vec::new()
        };
        self.agenda = day_agenda(&self.data, self.state.selected);
        let days = month_grid(self.mini.year, self.mini.month, first);
        self.marks = marked_days(&self.data, days[0], days[41].add_days(1));
        self.update_layout();
    }

    fn update_layout(&mut self) {
        let (w, h, scale) = self.size;
        let content = |agenda_scroll: f32| Content {
            view: self.state.view,
            page: &self.page,
            grid: self.grid.as_ref(),
            hours_scroll: self.scrollers.hours.offset(),
            year: self.period.year,
            year_marks: &self.year_marks,
            mini: self.mini,
            week_start: self.state.week_start,
            calendars: &self.data.calendars,
            agenda: &self.agenda,
            agenda_scroll,
            editor: self.editor.as_ref().map(|open| (&open.editor, open.anchor)),
            alarms: &self.data.alarms,
            alarms_scroll: self.scrollers.alarms.offset(),
            alarm_editor: self.alarm_editor.as_ref(),
            clocks: ClockContent {
                timers: &self.data.timers,
                timers_scroll: self.scrollers.timers.offset(),
                laps: self.data.stopwatch.laps.len(),
                lap_under_way: has_current_lap(&self.data.stopwatch),
                laps_scroll: self.scrollers.laps.offset(),
                cities: &self.data.world_clocks,
                world_scroll: self.scrollers.world.offset(),
                picker: self.picker.as_ref(),
            },
            card_at: self.card_at,
        };
        let agenda_off = self.scrollers.agenda.offset();
        let mut layout = Layout::new(w, h, scale, self.section, &content(agenda_off));
        let clamped_agenda = agenda_off.clamp(0.0, layout.agenda_max_scroll);
        if clamped_agenda != agenda_off {
            layout = Layout::new(w, h, scale, self.section, &content(clamped_agenda));
        }
        self.scrollers.agenda.set_bounds(layout.agenda_max_scroll, 0.0);
        if let Some(timeline) = &layout.timeline {
            self.scrollers.hours.set_bounds(timeline.max_scroll, 0.0);
        }
        if let Some(alarms) = &layout.alarms {
            self.scrollers.alarms.set_bounds(alarms.max_scroll, 0.0);
        }
        if let Some(timers) = &layout.timers {
            self.scrollers.timers.set_bounds(timers.max_scroll, 0.0);
        }
        if let Some(stopwatch) = &layout.stopwatch {
            self.scrollers.laps.set_bounds(stopwatch.max_scroll, 0.0);
        }
        if let Some(world) = &layout.world {
            self.scrollers.world.set_bounds(world.max_scroll, 0.0);
            if let (Some(picker), Some(card)) = (self.picker.as_mut(), &world.picker) {
                self.scrollers.picker.set_bounds(card.max_scroll, 0.0);
                picker.scroll = self.scrollers.picker.offset();
            }
        }
        self.layout = layout;
        self.rehover();
    }

    fn max_scroll_of(&self, kind: ScrollKind) -> f32 {
        match kind {
            ScrollKind::Hours => self.layout.timeline.as_ref().map_or(0.0, |t| t.max_scroll),
            ScrollKind::Agenda => self.layout.agenda_max_scroll,
            ScrollKind::Alarms => self.layout.alarms.as_ref().map_or(0.0, |a| a.max_scroll),
            ScrollKind::Timers => self.layout.timers.as_ref().map_or(0.0, |t| t.max_scroll),
            ScrollKind::Laps => self.layout.stopwatch.as_ref().map_or(0.0, |w| w.max_scroll),
            ScrollKind::World => self.layout.world.as_ref().map_or(0.0, |w| w.max_scroll),
            ScrollKind::Picker => self
                .layout
                .world
                .as_ref()
                .and_then(|w| w.picker.as_ref())
                .map_or(0.0, |p| p.max_scroll),
        }
    }

    fn viewport_of(&self, kind: ScrollKind) -> Option<RectF> {
        match kind {
            ScrollKind::Hours => self.layout.timeline.as_ref().map(|t| t.view),
            ScrollKind::Agenda => self.layout.has_agenda.then_some(self.layout.agenda_view),
            ScrollKind::Alarms => self.layout.alarms.as_ref().map(|a| a.area),
            ScrollKind::Timers => self.layout.timers.as_ref().map(|t| t.area),
            ScrollKind::Laps => self.layout.stopwatch.as_ref().map(|w| w.laps),
            ScrollKind::World => self.layout.world.as_ref().map(|w| w.area),
            ScrollKind::Picker => self.layout.world.as_ref()?.picker.as_ref().map(|p| p.list),
        }
    }

    fn mark_scrollbar(&mut self, kind: ScrollKind) {
        if let Some(vp) = self.viewport_of(kind) {
            let strip_w = 14.0 * self.layout.scale;
            self.damage_area(RectF::new(
                (vp.right() - strip_w).max(vp.x),
                vp.y,
                strip_w.min(vp.width),
                vp.height,
            ));
        }
    }

    fn scroll_by_kind(&mut self, kind: ScrollKind, delta: f32) -> bool {
        let max = self.max_scroll_of(kind);
        let scroller = self.scrollers.get_mut(kind);
        scroller.set_bounds(max, 0.0);
        let before_target = scroller.target();
        let next_target = (before_target + delta).clamp(0.0, scroller.max_offset);
        if next_target == before_target {
            return false;
        }
        scroller.scroll_by(delta);
        if scroller.reduced_motion() {
            self.update_layout();
            self.damage.mark(Damage::Pane);
        } else {
            self.mark_scrollbar(kind);
        }
        true
    }

    fn scroll_to_kind(&mut self, kind: ScrollKind, target: f32) -> bool {
        let delta = target - self.scrollers.get(kind).target();
        if delta.abs() <= 0.05 {
            return false;
        }
        self.scroll_by_kind(kind, delta)
    }

    fn jump_scroll(&mut self, kind: ScrollKind, offset: f32) {
        let max = self.max_scroll_of(kind);
        let scroller = self.scrollers.get_mut(kind);
        scroller.set_bounds(max.max(offset), 0.0);
        scroller.jump_to(offset);
        scroller.scrollbar_alpha = 0.0;
    }

    fn step_scrollers(&mut self, now: Instant) {
        if !self.scrollers.is_animating() {
            self.scrollers.last_step = None;
            return;
        }
        let dt = self.scrollers.last_step.map_or(1.0 / 120.0, |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        self.scrollers.last_step = Some(now);
        let mut moved = false;
        let mut faded_mask = 0u8;
        for (bit, kind) in ScrollKind::ALL.into_iter().enumerate() {
            let scroller = self.scrollers.get_mut(kind);
            if !scroller.is_animating() {
                continue;
            }
            let before_off = scroller.offset();
            let before_alpha = scroller.scrollbar_alpha;
            scroller.step(dt);
            if !scroller.is_animating() {
                scroller.scrollbar_alpha = 0.0;
            }
            if (scroller.offset() - before_off).abs() > 0.05 {
                moved = true;
            } else if (scroller.scrollbar_alpha - before_alpha).abs() > 0.005 {
                faded_mask |= 1 << bit;
            }
        }
        if !self.scrollers.is_animating() {
            self.scrollers.last_step = None;
        }
        if moved {
            self.update_layout();
            self.damage.mark(Damage::Pane);
        } else if faded_mask != 0 {
            for (bit, kind) in ScrollKind::ALL.into_iter().enumerate() {
                if faded_mask & (1 << bit) != 0 {
                    self.mark_scrollbar(kind);
                }
            }
        }
    }

    /// Scrolls the hours by `by` DIPs.
    fn scroll_hours(&mut self, by: f32) {
        if self.layout.timeline.is_some() {
            self.scroll_by_kind(ScrollKind::Hours, by);
        }
    }

    /// Scrolls the hours just enough to show `rect` (where something is now).
    fn reveal(&mut self, rect: Option<RectF>) {
        let Some(scroll) = rect.and_then(|rect| {
            self.layout
                .timeline
                .as_ref()
                .map(|timeline| timeline.scroll_showing(rect))
        }) else {
            return;
        };
        self.scroll_to_kind(ScrollKind::Hours, scroll);
    }

    /// Whether the hours of today are on show, with their "now" line.
    fn shows_now(&self) -> bool {
        match self.section {
            Section::Calendar => self
                .grid
                .as_ref()
                .is_some_and(|grid| grid.day_of(self.state.today).is_some()),
            // "Rings in 7 h 12 min" counts down by the minute.
            Section::Alarms => self
                .data
                .alarms
                .iter()
                .any(|alarm| alarm.is_active(&self.runtime)),
            // The cities' clocks, and the picker's.
            Section::WorldClock => !self.data.world_clocks.is_empty() || self.picker.is_some(),
            _ => false,
        }
    }

    /// When a running timer on show next changes, in milliseconds since the Unix epoch: its
    /// next second, or the next pixel its ring loses.
    fn next_live_change(&self, now_ms: u64) -> Option<u64> {
        let list = self.layout.timers.as_ref()?;
        let circumference = std::f32::consts::TAU * (RING - RING_WIDTH) * 0.5 * self.layout.scale;
        self.data
            .timers
            .iter()
            .filter(|timer| {
                list.row(timer.id).is_some_and(|row| {
                    row.rect.bottom() > list.area.y && row.rect.y < list.area.bottom()
                })
            })
            .filter_map(|timer| {
                let TimerState::Running { ends_at_ms } = timer.state else {
                    return None;
                };
                let left = ends_at_ms.checked_sub(now_ms).filter(|&left| left > 0)?;
                let second = ends_at_ms - (left.div_ceil(1000) - 1) * 1000;
                let step =
                    ((timer.duration_ms as f32 / circumference.max(1.0)) as u64).max(LIVE_STEP_MS);
                let ring = ends_at_ms - (left - 1) / step * step;
                Some(second.min(ring))
            })
            .min()
    }

    /// Whether the stopwatch runs on show: it redraws every frame.
    fn stopwatch_live(&self) -> bool {
        self.section == Section::Stopwatch && self.data.stopwatch.is_running()
    }

    /// What a running stopwatch or the running timers change on screen.
    fn live_rect(&self) -> Option<RectF> {
        match self.section {
            Section::Stopwatch => self
                .layout
                .stopwatch
                .as_ref()
                .map(|watch| watch.live_rect()),
            Section::Timer => self
                .layout
                .timers
                .as_ref()?
                .rows_rect(self.layout.scale, |id| {
                    self.data
                        .timer(id)
                        .is_some_and(|timer| matches!(timer.state, TimerState::Running { .. }))
                }),
            _ => None,
        }
    }

    /// Asks the clock thread for a wake each minute while the "now" line is on show, and at
    /// a running timer's next change while the timers are; nothing while minimized.
    fn update_watch(&mut self, minimized: bool) {
        let awake = !self.closing && !minimized;
        let minutes = awake && self.shows_now();
        let deadline = if awake {
            self.next_live_change((self.now_ms)())
        } else {
            None
        };
        self.minute_ticks = minutes;
        let mut state = self.watch.0.lock().unwrap();
        if state.minutes != minutes || state.deadline_ms != deadline {
            state.minutes = minutes;
            state.deadline_ms = deadline;
            drop(state);
            self.watch.1.notify_all();
        }
    }

    /// What is under the pointer again, after things moved under it.
    fn rehover(&mut self) {
        let hover = self.pointer.and_then(|(x, y)| self.layout.hit(x, y));
        self.set_hovered(hover);
    }

    fn set_hovered(&mut self, hover: Option<Hit>) {
        let old = self.state.hovered;
        if old != hover {
            self.state.hovered = hover;
            self.mark_hit(old);
            self.mark_hit(hover);
        }
        self.state.nav.hovered = match hover {
            Some(Hit::Nav(button)) => Some(button),
            _ => None,
        };
        let row = match hover {
            Some(Hit::Section(section)) => Some(section),
            _ => None,
        };
        if self.sidebar.set_hovered(row) {
            if self.reduced_motion() {
                let _ = self.sidebar.step(Instant::now(), &self.layout);
                self.state.sidebar = self.sidebar.motion();
            }
            self.damage.mark(Damage::Sidebar);
        }
    }

    fn localize(&mut self, lang: Language, h24: bool) {
        if self.lang != lang || self.state.h24 != h24 {
            self.lang = lang;
            self.data.translate_default_calendars(lang);
            self.strings = calendar_strings(lang);
            self.ui = ui_strings(lang);
            self.state.h24 = h24;
            // An open pop-up list holds labels in the old language.
            self.popup = None;
            self.damage = Damage::Full;
        }
    }

    fn set_appearance(&mut self, appearance: Appearance) {
        if self.state.appearance != appearance {
            self.state.appearance = appearance;
            self.sync_reduced_motion();
            self.damage = Damage::Full;
        }
        self.localize(
            appearance.menu_bar.language.resolve(system_ui_language()),
            appearance
                .menu_bar
                .clock_24h
                .unwrap_or_else(system_prefers_24h_clock),
        );
    }

    /// "Today" and "now" follow the clock: at midnight, every minute while the hours of today
    /// are on show, and whenever the window is looked at again.
    fn refresh_today(&mut self) {
        let (today, now) = (self.clock)();
        if today != self.state.today {
            self.state.today = today;
            self.damage = Damage::Full;
        }
        if now != self.state.now {
            self.state.now = now;
            if self.shows_now() {
                self.damage.mark(Damage::Pane);
            }
            // A minute later, the shell may have rung a one-time alarm.
            if self.section == Section::Alarms {
                self.reload_runtime();
            }
        }
    }

    /// Selects `day`, turning the page to the period it is in when that is not the one on
    /// show.
    fn select(&mut self, day: Date) {
        let start = period_start(self.state.view, day, self.state.week_start);
        let month = day.first_of_month();
        if self.state.selected == day && self.period == start && self.mini == month {
            return;
        }
        if self.state.selected != day && self.layout.has_agenda {
            // The day's agenda crossfades into the new day's.
            self.begin_fade(FadeKind::Agenda, self.layout.agenda);
        }
        // A day of another month turns the small month too.
        let mini_leaving = (self.mini != month).then(|| {
            let direction = (month.to_days() - self.mini.to_days()).signum() as f32;
            ((self.layout.mini.clone(), self.marks.clone()), direction)
        });
        self.state.selected = day;
        self.jump_scroll(ScrollKind::Agenda, 0.0);
        self.mini = month;
        if start != self.period {
            self.begin_slide(start);
            self.period = start;
        }
        self.refresh();
        if let Some((leaving, direction)) = mini_leaving {
            self.begin_mini_slide(leaving, direction);
        }
        self.damage = Damage::Full;
    }

    /// Slides the small month that was on show (`leaving`) out, and the new one in from the
    /// side it comes from (`direction` +1 for a later month).
    fn begin_mini_slide(&mut self, leaving: (MiniMonth, Vec<(Date, u32)>), direction: f32) {
        if self.reduced_motion() || self.section != Section::Calendar || direction == 0.0 {
            return;
        }
        let (mini, marks) = leaving;
        self.mini_slide = Some(MiniSlideState {
            mini,
            marks,
            direction,
            progress: 0.0,
            velocity: 0.0,
            last: None,
        });
        self.damage_area(inflate(mini_bounds(&self.layout.mini), 4.0));
    }

    /// Turns the page to the period that `day` is in, without changing the selected day.
    fn show_period(&mut self, day: Date) {
        let start = period_start(self.state.view, day, self.state.week_start);
        if start == self.period {
            return;
        }
        self.begin_slide(start);
        self.period = start;
        if self.state.view == CalendarView::Month {
            self.mini = start;
        }
        self.refresh();
        self.damage = Damage::Full;
    }

    /// The previous (`-1`) or next (`1`) period. The selected day goes along in the day and
    /// the week, which show it; a month or a year turns like a page.
    fn turn(&mut self, by: i64) {
        let selected = self.state.selected;
        match self.state.view {
            CalendarView::Day => self.select(selected.add_days(by)),
            CalendarView::Week => self.select(selected.add_days(7 * by)),
            CalendarView::Month => self.show_period(self.period.add_months(by)),
            CalendarView::Year => self.show_period(self.period.add_months(12 * by)),
        }
    }

    fn begin_slide(&mut self, to: Date) {
        if self.reduced_motion() {
            self.slide = None;
            return;
        }
        self.slide = Some(SlideState {
            layout: self.layout.clone(),
            page: self.page.clone(),
            direction: if to > self.period { 1.0 } else { -1.0 },
            progress: 0.0,
            velocity: 0.0,
            last: None,
        });
    }

    /// What the window shows of the page now, to zoom from: `None` before it was drawn.
    fn snapshot(&self) -> Option<(Vec<u32>, Region)> {
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        if self.frame.len() != w * h || w == 0 {
            return None;
        }
        let x = (self.layout.pane.x.max(0.0) as usize).min(w);
        let y = (self.layout.grid.y.max(0.0) as usize).min(h);
        let (rw, rh) = (w - x, h - y);
        if rw == 0 || rh == 0 {
            return None;
        }
        let mut pixels = Vec::with_capacity(rw * rh);
        for row in y..h {
            pixels.extend_from_slice(&self.frame[row * w + x..(row + 1) * w]);
        }
        Some((pixels, (x, y, rw, rh)))
    }

    /// Changes the view to `view` around `day`: the day and the week select it. The old page
    /// zooms: into `focus` (where the new period is on it; found when `None`), or out to
    /// where it sits on the new page.
    fn switch_view(&mut self, view: CalendarView, day: Date, focus: Option<RectF>) {
        let old = self.state.view;
        self.dismiss_editor();
        if old == view {
            self.select(day);
            return;
        }
        let snapshot = (!self.reduced_motion()).then(|| self.snapshot()).flatten();
        let (old_period, old_days) = (self.period, period_days(old, self.period));
        let start = period_start(view, day, self.state.week_start);
        let focus = focus.or_else(|| self.layout.span_rect(start, period_days(view, start)));

        self.state.view = view;
        self.data.settings.view = view;
        self.save();
        self.slide = None;
        self.zoom = None;
        self.state.drag = None;
        self.state.time_drag = None;
        self.press = None;
        self.state.keyboard_focus = None;
        self.period = start;
        if matches!(view, CalendarView::Day | CalendarView::Week) {
            self.state.selected = day;
            self.mini = day.first_of_month();
            self.jump_scroll(ScrollKind::Agenda, 0.0);
        }
        self.refresh();
        self.damage = Damage::Full;

        let Some((pixels, region)) = snapshot else {
            return;
        };
        let target = if view_rank(view) < view_rank(old) {
            // Into the part the new view opens: it grows until that part fills the page.
            focus.map(|focus| {
                let r = RectF::new(
                    region.0 as f32,
                    region.1 as f32,
                    region.2 as f32,
                    region.3 as f32,
                );
                let (kx, ky) = (
                    (r.width / focus.width.max(1.0)).min(8.0),
                    (r.height / focus.height.max(1.0)).min(8.0),
                );
                RectF::new(
                    r.x - (focus.x - r.x) * kx,
                    r.y - (focus.y - r.y) * ky,
                    r.width * kx,
                    r.height * ky,
                )
            })
        } else {
            self.layout.span_rect(old_period, old_days)
        };
        if let Some(target) = target {
            self.zoom = Some(ZoomState {
                pixels,
                region,
                target,
                progress: 0.0,
                velocity: 0.0,
                last: None,
            });
        }
    }

    fn turn_mini(&mut self, months: i64) {
        let leaving = (self.layout.mini.clone(), self.marks.clone());
        self.mini = self.mini.add_months(months).first_of_month();
        self.refresh();
        self.begin_mini_slide(leaving, months.signum() as f32);
        self.damage.mark(Damage::Sidebar);
    }

    fn go_today(&mut self) {
        self.refresh_today();
        self.select(self.state.today);
        // The hours come to now, with a little of the morning over it.
        if self.layout.timeline.is_some() {
            let now = self.state.now.minutes() - 90;
            self.jump_scroll(ScrollKind::Hours, scroll_to_minute(now.max(0)));
            self.update_layout();
            self.damage.mark(Damage::Pane);
        }
    }

    fn show_section(&mut self, section: Section) {
        if section_ready(section) && self.section != section {
            // What the pane showed fades out over the new section.
            let pane = self.layout.pane;
            self.dismiss_editor();
            self.dismiss_alarm_editor();
            self.popup = None;
            self.drop_card();
            self.card_pop = None;
            self.mini_slide = None;
            self.fades.clear();
            self.begin_fade(FadeKind::Section, pane);
            self.picker = None;
            self.state.keyboard_focus = None;
            self.section = section;
            self.update_layout();
            if self.reduced_motion() {
                self.sidebar.snap(&self.layout);
                let _ = self.sidebar.step(Instant::now(), &self.layout);
                self.state.sidebar = self.sidebar.motion();
            }
            self.damage = Damage::Full;
        }
    }

    /// Changes the view from the toolbar or the keyboard: around the selected day when it is
    /// on show, else around the period on show.
    fn show_view(&mut self, view: CalendarView) {
        if self.state.view == view {
            return;
        }
        let old = self.state.view;
        let selected = self.state.selected;
        let on_show = (0..period_days(old, self.period))
            .contains(&(selected.to_days() - self.period.to_days()));
        self.switch_view(view, if on_show { selected } else { self.period }, None);
    }

    fn toggle_calendar(&mut self, id: ItemId) {
        if let Some(calendar) = self
            .data
            .calendars
            .iter_mut()
            .find(|calendar| calendar.id == id)
        {
            calendar.visible = !calendar.visible;
            self.save();
            self.refresh();
            self.damage = Damage::Full;
        }
    }

    /// Moves an event (every occurrence, when it repeats) by whole days.
    fn move_event(&mut self, event: ItemId, days: i64) {
        self.shift_event(event, days * MINUTES_PER_DAY, days * MINUTES_PER_DAY);
    }

    /// Moves when an event starts and when it ends by so many minutes (every occurrence, when
    /// it repeats). It never ends before it starts.
    fn shift_event(&mut self, event: ItemId, start_by: i64, end_by: i64) {
        let Some(stored) = self.data.event_mut(event) else {
            return;
        };
        if start_by == 0 && end_by == 0 {
            return;
        }
        let first_day = stored.start.date;
        stored.start = stored.start.add_minutes(start_by);
        stored.end = stored
            .end
            .add_minutes(end_by)
            .max(stored.start.add_minutes(1));
        // Occurrences taken out move with the series.
        let days = stored.start.date.to_days() - first_day.to_days();
        for skipped in &mut stored.skipped {
            *skipped = skipped.add_days(days);
        }
        self.save();
        self.refresh();
        self.damage = Damage::Full;
    }

    fn open_editor(&mut self, editor: Editor, anchor: Date) {
        self.switch = SwitchPhysics::default();
        self.state.switch_motion = None;
        self.popup = None;
        let focused = self.state.keyboard_focus.take().is_some();
        self.state.drag = None;
        self.state.time_drag = None;
        self.press = None;
        // Among the hours, what the card points at comes into sight first.
        if let Some(timeline) = &self.layout.timeline {
            let place = match editor.id {
                Some(id) => timeline.block(id, editor.opened),
                None if editor.all_day => None,
                None => timeline
                    .span_rects(editor.opened, editor.opened.add_minutes(60))
                    .first()
                    .copied(),
            };
            self.reveal(place);
        }
        self.editor = Some(OpenEditor { editor, anchor });
        self.card_at = None;
        self.update_layout();
        // The sidebar changes only when a focus ring left it.
        self.damage
            .mark(if focused { Damage::Full } else { Damage::Pane });
        if let Some(card) = self.open_card() {
            self.begin_pop(card, true);
        }
    }

    /// Opens the editor on a new event on `day`.
    fn new_event(&mut self, day: Date) {
        let (today, now) = (self.clock)();
        self.new_event_at(default_start(day, today, now));
    }

    fn new_event_at(&mut self, start: DateTime) {
        self.select(start.date);
        let editor = Editor::new_event(&self.data, start, self.lang, self.state.h24);
        self.open_editor(editor, start.date);
    }

    /// Opens the editor on a new event that lasts all of `day`.
    fn new_all_day_event(&mut self, day: Date) {
        self.select(day);
        let mut editor = Editor::new_event(&self.data, day.at(9, 0), self.lang, self.state.h24);
        editor.set_all_day(true);
        self.open_editor(editor, day);
    }

    /// Opens the editor on an event's occurrence, its card pointing at `anchor`.
    fn open_event(&mut self, event: ItemId, start: DateTime, anchor: Date) {
        let Some(stored) = self.data.event(event) else {
            return;
        };
        let editor = Editor::for_event(&self.data, stored, start, self.lang, self.state.h24);
        self.select(anchor);
        self.open_editor(editor, anchor);
    }

    /// Deletes an event from the keyboard: one that repeats asks which occurrences first.
    fn delete_event(&mut self, event: ItemId, start: DateTime) {
        let Some(stored) = self.data.event(event) else {
            return;
        };
        if stored.repeat.repeats() {
            self.open_event(event, start, self.state.selected);
            let outcome = self
                .editor
                .as_mut()
                .map(|open| open.editor.activate(EditorField::Delete));
            if let Some(outcome) = outcome {
                self.editor_outcome(outcome, true);
            }
            return;
        }
        self.data.events.retain(|stored| stored.id != event);
        self.state.keyboard_focus = None;
        self.save();
        self.refresh();
        self.damage = Damage::Full;
    }

    fn close_editor(&mut self, how: Close) {
        if self.editor.is_none() {
            return;
        }
        self.drop_card();
        if let Some(card) = self.open_card() {
            self.begin_pop(card, false);
        }
        let Some(open) = self.editor.take() else {
            return;
        };
        self.switch = SwitchPhysics::default();
        self.state.switch_motion = None;
        self.popup = None;
        self.press = None;
        let mut go_to = None;
        let changed = match how {
            Close::Save => {
                open.editor.apply(&mut self.data, self.strings.new_event);
                go_to = Some(open.editor.start_day());
                true
            }
            Close::Discard => false,
            Close::Delete(scope) => open.editor.delete(&mut self.data, scope),
        };
        if changed {
            self.save();
        }
        self.refresh();
        self.damage = Damage::Full;
        if let Some(day) = go_to {
            self.select(day);
        }
    }

    /// A click outside the editor: what was typed is kept, as with a popover on macOS. A new
    /// event nothing was typed into is not made.
    fn dismiss_editor(&mut self) {
        let Some(open) = self.editor.as_mut() else {
            return;
        };
        open.editor.commit();
        let untouched = open.editor.id.is_none() && open.editor.title.text().trim().is_empty();
        self.close_editor(if untouched {
            Close::Discard
        } else {
            Close::Save
        });
    }

    /// Carries the open card, whichever it is, `(dx, dy)` from where it rested, kept inside the
    /// window.
    /// The page is drawn once without it; the card is drawn afresh over a copy of the page at
    /// each step, so its glass shows what it is over as it goes.
    fn drag_card(&mut self, dx: f32, dy: f32) {
        let s = self.layout.scale;
        let Some(card) = self.open_card().filter(|_| self.card_pop.is_none()) else {
            return;
        };
        let from = match self.card_drag {
            Some(from) => from,
            None => {
                // The page where it rested is drawn again, without it.
                self.damage_area(inflate(card, CARD_REACH * s));
                self.card_drag = Some(card);
                card
            }
        };
        // The layout keeps it inside the window.
        self.card_at = Some(((from.x + dx).round() / s, (from.y + dy).round() / s));
        self.update_layout();
        let after = self.open_card().unwrap_or(card);
        if after == card {
            return;
        }
        self.compose_area(inflate(union(card, after), CARD_REACH * s));
    }

    /// Sets the carried card down where it is: it stays there while it is open, drawn into the
    /// page again.
    fn drop_card(&mut self) {
        if self.card_drag.take().is_none() {
            return;
        }
        self.scene.let_card_page_go();
        if let Some(card) = self.open_card() {
            self.damage_area(inflate(card, CARD_REACH * self.layout.scale));
        }
    }

    /// What the editor's `outcome` asks for; `behind` says whether what changed shows behind
    /// the card too (a new whole-day event's days and colour, in the week's strip).
    fn editor_outcome(&mut self, outcome: EditorOutcome, behind: bool) {
        match outcome {
            EditorOutcome::Kept => {}
            EditorOutcome::Redraw if behind => {
                self.update_layout();
                self.damage.mark(Damage::Pane);
            }
            EditorOutcome::Redraw => {
                let card = self.open_card();
                self.update_layout();
                self.repaint_card(card);
            }
            EditorOutcome::Save => self.close_editor(Close::Save),
            EditorOutcome::Cancel => self.close_editor(Close::Discard),
            EditorOutcome::Delete(scope) => self.close_editor(Close::Delete(scope)),
        }
    }

    /// Runs `act` on the open editor; the switch's knob slides when "all day" changed.
    fn with_editor(
        &mut self,
        act: impl FnOnce(&mut Editor, &mut SystemClipboard) -> EditorOutcome,
    ) {
        let Some(open) = self.editor.as_mut() else {
            return;
        };
        let was = open.editor.all_day;
        let shown = |editor: &Editor| (editor.all_day, editor.calendar, editor.start, editor.end);
        let before = shown(&open.editor);
        let outcome = act(&mut open.editor, &mut self.clipboard);
        if open.editor.all_day != was {
            self.switch.begin(Toggle::AllDay, was);
        }
        let behind = shown(&open.editor) != before;
        self.editor_outcome(outcome, behind);
    }

    /// The character of a text field of the editor nearest to `x`.
    fn field_index(&mut self, field: EditorField, x: f32) -> Option<usize> {
        let s = self.layout.scale;
        let card = self.layout.editor.as_ref()?;
        let rect = EditorLayout::text_rect(field, card.field(field)?, s);
        let style = Scene::field_style(field, &Scene::palette(&self.state), s);
        let text = self.editor.as_ref()?.editor.text_field(field)?;
        Some(text.index_at(self.scene.text(), rect, x, &style))
    }

    fn popup_is_open(&self) -> bool {
        self.popup.as_ref().is_some_and(PopupList::is_open)
    }

    fn popup_button_rect(&self, id: CalendarPopup) -> Option<RectF> {
        match id {
            CalendarPopup::Repeat => self.layout.editor.as_ref()?.field(EditorField::Repeat),
            CalendarPopup::Alert => self.layout.editor.as_ref()?.field(EditorField::Alert),
            CalendarPopup::Calendar => self.layout.editor.as_ref()?.field(EditorField::Calendar),
            CalendarPopup::Sound => self
                .layout
                .alarms
                .as_ref()?
                .editor
                .as_ref()?
                .field(AlarmField::Sound),
        }
    }

    fn mark_popup(&mut self) {
        if let Some(region) = self.popup.as_ref().map(PopupList::region) {
            self.damage_area(region);
        }
    }

    fn open_popup(&mut self, id: CalendarPopup, pointer: Option<(f32, f32)>) {
        let Some(button) = self.popup_button_rect(id) else {
            return;
        };
        let now = Instant::now();
        let Some(mut list) = self.scene.open_popup(
            id,
            button,
            &self.layout,
            &self.data,
            self.editor.as_ref().map(|open| &open.editor),
            self.alarm_editor.as_ref(),
            self.strings,
            now,
        ) else {
            return;
        };
        list.set_reduced_motion(self.reduced_motion());
        match pointer {
            Some((x, y)) => {
                list.press(x, y, true, now);
            }
            None => {
                list.highlight(list.checked);
            }
        }
        self.mark_popup();
        self.popup = Some(list);
        self.mark_popup();
        self.state.hovered = None;
        self.state.pressed = None;
        self.press = None;
    }

    fn close_popup(&mut self) {
        if let Some(list) = self.popup.as_mut() {
            list.close(Instant::now());
            self.mark_popup();
        }
    }

    fn choose_popup(&mut self, index: usize) {
        let Some(id) = self.popup.as_ref().map(|list| list.id) else {
            return;
        };
        self.close_popup();
        match id {
            CalendarPopup::Repeat => {
                if let Some(&unit) = REPEAT_UNITS.get(index) {
                    self.with_editor(|editor, _| {
                        editor.repeat = unit;
                        EditorOutcome::Redraw
                    });
                }
            }
            CalendarPopup::Alert => {
                let current = self.editor.as_ref().map(|open| open.editor.alert);
                if let Some(current) = current
                    && let Some(&choice) = alert_choices(current).get(index)
                {
                    self.with_editor(|editor, _| {
                        editor.alert = choice;
                        EditorOutcome::Redraw
                    });
                }
            }
            CalendarPopup::Calendar => {
                let cal = self
                    .editor
                    .as_ref()
                    .and_then(|open| open.editor.calendars().get(index).copied());
                if let Some(cal) = cal {
                    self.with_editor(|editor, _| {
                        editor.calendar = cal;
                        EditorOutcome::Redraw
                    });
                }
            }
            CalendarPopup::Sound => {
                let sound = (index as u8 + 1).clamp(1, ALARM_SOUNDS);
                self.with_alarm_editor(|editor, _| {
                    if editor.sound != sound {
                        editor.sound = sound;
                        editor.touched = true;
                    }
                    EditorOutcome::Redraw
                });
            }
        }
    }

    fn apply_popup_release(&mut self, release: PopupRelease) {
        match release {
            PopupRelease::Keep => {}
            PopupRelease::Choose(index) => self.choose_popup(index),
            PopupRelease::Dismiss => self.close_popup(),
        }
    }

    /// Does what a control does when it is clicked, or when Enter is pressed on it.
    fn activate(&mut self, hit: Hit) {
        if bounces(hit) {
            self.buttons.kick(hit);
        }
        match hit {
            Hit::Section(section) => self.show_section(section),
            Hit::MiniPrev => self.turn_mini(-1),
            Hit::MiniNext => self.turn_mini(1),
            // "+N more" over the week's hours opens the day, where its agenda lists them all.
            Hit::More(day) if self.state.view == CalendarView::Week => {
                self.switch_view(CalendarView::Day, day, None);
            }
            Hit::MiniDay(day) | Hit::Day(day) | Hit::More(day) => self.select(day),
            Hit::CalendarToggle(id) => self.toggle_calendar(id),
            Hit::Add if self.section == Section::Alarms => self.new_alarm(),
            Hit::Add if self.section == Section::Timer => self.focus_composer(),
            Hit::Add if self.section == Section::WorldClock => self.open_picker(),
            Hit::Add => self.new_event(self.state.selected),
            Hit::View(view) => self.show_view(view),
            Hit::Today => self.go_today(),
            Hit::Nav(NavButton::Back) => self.turn(-1),
            Hit::Nav(NavButton::Forward) => self.turn(1),
            Hit::Chip { event, start, day }
            | Hit::Block { event, start, day }
            | Hit::BlockEnd { event, start, day } => self.open_event(event, start, day),
            Hit::DayHeader(day) => {
                let focus = self.layout.rect_of(hit);
                self.switch_view(CalendarView::Day, day, focus);
            }
            Hit::Slot(at) => self.select(at.date),
            Hit::YearMonth(month) => {
                let focus = self
                    .layout
                    .span_rect(month, period_days(CalendarView::Month, month));
                self.switch_view(CalendarView::Month, month, focus);
            }
            Hit::YearDay(day) => {
                let focus = self.layout.rect_of(hit);
                self.switch_view(CalendarView::Day, day, focus);
            }
            Hit::Agenda { event, start } => self.open_event(event, start, self.state.selected),
            Hit::Editor(EditorHit::Card) => {}
            Hit::Editor(EditorHit::Field(EditorField::Repeat)) => {
                self.open_popup(CalendarPopup::Repeat, None);
            }
            Hit::Editor(EditorHit::Field(EditorField::Alert)) => {
                self.open_popup(CalendarPopup::Alert, None);
            }
            Hit::Editor(EditorHit::Field(EditorField::Calendar)) => {
                self.open_popup(CalendarPopup::Calendar, None);
            }
            Hit::Editor(EditorHit::Field(field)) => {
                self.with_editor(|editor, _| editor.activate(field));
            }
            Hit::Alarm(AlarmHit::Row(id)) => self.open_alarm(id),
            Hit::Alarm(AlarmHit::Switch(id)) => self.toggle_alarm(id),
            Hit::Alarm(AlarmHit::Card) => {}
            Hit::Alarm(AlarmHit::Field(AlarmField::Sound)) => {
                self.open_popup(CalendarPopup::Sound, None);
            }
            Hit::Alarm(AlarmHit::Field(field)) => {
                self.with_alarm_editor(|editor, _| editor.activate(field));
            }
            Hit::Timer(hit) => self.timer_activate(hit),
            Hit::Stopwatch(hit) => self.stopwatch_activate(hit),
            Hit::World(hit) => self.world_activate(hit),
        }
    }

    /// "+" and Ctrl+N in the Timer section: the duration field takes the keyboard, its text
    /// selected.
    fn focus_composer(&mut self) {
        self.composer.duration.select_all();
        self.state.keyboard_focus = Some(Hit::Timer(TimerHit::Composer(ComposerField::Duration)));
        self.damage = Damage::Full;
    }

    /// Start on the composer, or Enter in it: a timer of the duration typed. Text that is no
    /// duration shows red, and the field takes the keyboard.
    fn start_composed(&mut self) {
        match self.composer.duration_ms() {
            Some(duration) => self.make_timer(duration),
            None => {
                self.composer.invalid = true;
                self.composer.duration.select_all();
                self.state.keyboard_focus =
                    Some(Hit::Timer(TimerHit::Composer(ComposerField::Duration)));
                self.damage = Damage::Full;
            }
        }
    }

    /// A timer of `duration_ms` running from now, at the top of the list.
    fn make_timer(&mut self, duration_ms: u64) {
        let now = (self.now_ms)();
        self.composer.invalid = false;
        self.composer.make(&mut self.data, duration_ms, now);
        self.jump_scroll(ScrollKind::Timers, 0.0);
        self.save();
        self.update_layout();
        self.damage = Damage::Full;
    }

    /// A timer's button, or a control of the composer.
    fn timer_activate(&mut self, hit: TimerHit) {
        let now = (self.now_ms)();
        let id = match hit {
            TimerHit::Composer(ComposerField::Duration | ComposerField::Label) => {
                self.state.keyboard_focus = Some(Hit::Timer(hit));
                self.damage = Damage::Full;
                return;
            }
            TimerHit::Composer(ComposerField::Start) => return self.start_composed(),
            TimerHit::Composer(ComposerField::Preset(index)) => {
                if let Some(&minutes) = PRESETS.get(index) {
                    self.make_timer(minutes * 60_000);
                }
                return;
            }
            TimerHit::Row(_) => return,
            TimerHit::Primary(id) | TimerHit::Secondary(id) => id,
        };
        let Some(timer) = self.data.timer(id) else {
            return;
        };
        let (primary, secondary) = timers::actions(timer, now);
        let action = if matches!(hit, TimerHit::Primary(_)) {
            primary
        } else {
            secondary
        };
        if action == TimerAction::Delete {
            self.delete_timer(id);
        } else if timers::act(&mut self.data, id, action, now) {
            self.save();
            self.update_layout();
            self.damage.mark(Damage::Pane);
        }
    }

    /// Takes a timer away; the keyboard goes on to the next one.
    fn delete_timer(&mut self, id: ItemId) {
        let rows: Vec<ItemId> = self.data.timers.iter().map(|timer| timer.id).collect();
        if !timers::act(&mut self.data, id, TimerAction::Delete, (self.now_ms)()) {
            return;
        }
        if let Some(Hit::Timer(
            TimerHit::Primary(focused) | TimerHit::Secondary(focused) | TimerHit::Row(focused),
        )) = self.state.keyboard_focus
            && focused == id
        {
            let at = rows.iter().position(|&row| row == id).unwrap_or(0);
            let left: Vec<ItemId> = self.data.timers.iter().map(|timer| timer.id).collect();
            self.state.keyboard_focus = left
                .get(at.min(left.len().saturating_sub(1)))
                .map(|&next| Hit::Timer(TimerHit::Primary(next)));
        }
        self.save();
        self.update_layout();
        self.damage = Damage::Full;
    }

    /// The stopwatch's buttons: Lap or Reset, and Start or Stop.
    fn stopwatch_activate(&mut self, hit: StopwatchHit) {
        let now = (self.now_ms)();
        let watch = &mut self.data.stopwatch;
        match hit {
            StopwatchHit::Left if watch.is_running() => watch.lap(now),
            StopwatchHit::Left => {
                watch.reset();
                self.jump_scroll(ScrollKind::Laps, 0.0);
            }
            StopwatchHit::Right if watch.is_running() => watch.pause(now),
            StopwatchHit::Right => watch.start(now),
        }
        // At zero the left button is gone: the keyboard moves to Start.
        if !has_current_lap(&self.data.stopwatch)
            && self.state.keyboard_focus == Some(Hit::Stopwatch(StopwatchHit::Left))
        {
            self.state.keyboard_focus = Some(Hit::Stopwatch(StopwatchHit::Right));
        }
        self.save();
        self.update_layout();
        self.damage.mark(Damage::Pane);
    }

    fn world_activate(&mut self, hit: WorldHit) {
        match hit {
            WorldHit::Remove(id) => self.remove_city(id),
            WorldHit::SearchClear => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.clear();
                    self.jump_scroll(ScrollKind::Picker, 0.0);
                    self.update_layout();
                    self.damage.mark(Damage::Pane);
                }
            }
            WorldHit::Result(index) => {
                let city = self
                    .picker
                    .as_ref()
                    .and_then(|picker| picker.results.get(index).copied());
                if let Some(city) = city {
                    self.add_city(city, false);
                }
            }
            WorldHit::Row(_) | WorldHit::Search | WorldHit::Card => {}
        }
    }

    fn open_picker(&mut self) {
        self.picker = Some(CityPicker::new(self.lang));
        self.jump_scroll(ScrollKind::Picker, 0.0);
        self.card_at = None;
        self.state.keyboard_focus = None;
        self.press = None;
        self.update_layout();
        self.damage = Damage::Full;
        if let Some(card) = self.open_card() {
            self.begin_pop(card, true);
        }
    }

    fn close_picker(&mut self) {
        let Some(card) = self.open_card().filter(|_| self.picker.is_some()) else {
            return;
        };
        self.drop_card();
        self.begin_pop(card, false);
        self.picker = None;
        self.press = None;
        self.update_layout();
        self.damage = Damage::Full;
    }

    /// Puts `city` on the world clock (a city already on it is only shown) and closes the
    /// picker; with `keyboard`, the city's card takes the keyboard.
    fn add_city(&mut self, city: &'static City, keyboard: bool) {
        if let Some(card) = self.open_card().filter(|_| self.picker.is_some()) {
            self.drop_card();
            self.begin_pop(card, false);
        }
        let known = self
            .data
            .world_clocks
            .iter()
            .find(|clock| clock.city == city.name_en)
            .map(|clock| clock.id);
        let id = known.unwrap_or_else(|| {
            let id = self.data.new_id();
            self.data.world_clocks.push(WorldClock {
                id,
                city: city.name_en.to_string(),
                zone: city.zone.to_string(),
            });
            id
        });
        if known.is_none() {
            self.save();
        }
        self.picker = None;
        self.press = None;
        self.update_layout();
        if keyboard {
            self.state.keyboard_focus = Some(Hit::World(WorldHit::Row(id)));
        }
        self.reveal_card(Hit::World(WorldHit::Row(id)));
        self.damage = Damage::Full;
    }

    /// Takes a city off the world clock; the keyboard goes on to the next one.
    fn remove_city(&mut self, id: ItemId) {
        let Some(at) = self
            .data
            .world_clocks
            .iter()
            .position(|clock| clock.id == id)
        else {
            return;
        };
        self.data.world_clocks.remove(at);
        if let Some(Hit::World(WorldHit::Row(focused) | WorldHit::Remove(focused))) =
            self.state.keyboard_focus
            && focused == id
        {
            let left = &self.data.world_clocks;
            self.state.keyboard_focus = left
                .get(at.min(left.len().saturating_sub(1)))
                .map(|clock| Hit::World(WorldHit::Row(clock.id)));
        }
        self.save();
        self.update_layout();
        self.damage = Damage::Full;
    }

    /// Scrolls the timers or the cities just enough to show the card of `hit`.
    fn reveal_card(&mut self, hit: Hit) {
        let s = self.layout.scale;
        match hit {
            Hit::Timer(TimerHit::Primary(id) | TimerHit::Secondary(id) | TimerHit::Row(id)) => {
                let Some(list) = self.layout.timers.as_ref() else {
                    return;
                };
                let Some(row) = list.row(id) else {
                    return;
                };
                let target = list.scroll_showing(row.rect, self.scrollers.timers.offset(), s);
                self.scroll_to_kind(ScrollKind::Timers, target);
            }
            Hit::World(WorldHit::Row(id) | WorldHit::Remove(id)) => {
                let Some(list) = self.layout.world.as_ref() else {
                    return;
                };
                let Some(row) = list.row(id) else {
                    return;
                };
                let target = list.scroll_showing(row.rect, self.scrollers.world.offset(), s);
                self.scroll_to_kind(ScrollKind::World, target);
            }
            _ => {}
        }
    }

    /// The character of a text field of the composer nearest to `x`.
    fn composer_index(&mut self, field: ComposerField, x: f32) -> Option<usize> {
        let s = self.layout.scale;
        let rect = ComposerLayout::text_rect(self.layout.timers.as_ref()?.composer.field(field), s);
        let style = Scene::clock_field_style(
            field == ComposerField::Duration,
            &Scene::palette(&self.state),
            s,
        );
        let text = self.composer.text_field(field)?;
        Some(text.index_at(self.scene.text(), rect, x, &style))
    }

    /// The character of the city picker's search nearest to `x` (matches `draw_search_field`).
    fn search_index(&mut self, x: f32) -> Option<usize> {
        let s = self.layout.scale;
        let rect = self.layout.world.as_ref()?.picker.as_ref()?.search_text(s);
        let palette = Scene::palette(&self.state);
        let style = FieldStyle {
            face: FontFace::Regular,
            size_px: (Typography::CAPTION * s).round(),
            text: palette.primary,
            placeholder: palette.primary,
            selection: palette.blue,
            caret: palette.blue,
        };
        let text = &self.picker.as_ref()?.query;
        Some(text.index_at(self.scene.text(), rect, x, &style))
    }

    /// A press on a text field of the composer: the caret goes there (a double click picks
    /// the word), and a drag selects.
    fn composer_pressed(&mut self, field: ComposerField, x: f32, mods: WinModifiers, double: bool) {
        let index = self.composer_index(field, x);
        self.state.keyboard_focus = Some(Hit::Timer(TimerHit::Composer(field)));
        if let (Some(text), Some(index)) = (self.composer.text_field_mut(field), index) {
            if double {
                text.select_word(index);
            } else {
                text.move_to(index, mods.shift);
            }
        }
        self.press = Some(Press::ComposerText(field));
        self.damage = Damage::Full;
    }

    /// A press on the picker's search field.
    fn search_pressed(&mut self, x: f32, mods: WinModifiers, double: bool) {
        let index = self.search_index(x);
        if let (Some(picker), Some(index)) = (self.picker.as_mut(), index) {
            if double {
                picker.query.select_word(index);
            } else {
                picker.query.move_to(index, mods.shift);
            }
        }
        self.press = Some(Press::SearchText);
        self.damage.mark(Damage::Pane);
    }

    /// What a key or a character did in the city picker.
    fn picker_outcome(&mut self, outcome: PickerOutcome, keyboard: bool) {
        match outcome {
            PickerOutcome::Kept => {}
            PickerOutcome::Redraw => {
                if let Some(picker) = self.picker.as_ref()
                    && picker.scroll == 0.0
                    && self.scrollers.picker.offset() != 0.0
                {
                    self.jump_scroll(ScrollKind::Picker, 0.0);
                }
                self.update_layout();
                self.damage.mark(Damage::Pane);
            }
            PickerOutcome::Moved => {
                // The highlighted city comes into sight.
                let s = self.layout.scale;
                let target = self
                    .layout
                    .world
                    .as_ref()
                    .and_then(|world| world.picker.as_ref())
                    .zip(self.picker.as_ref())
                    .map(|(card, picker)| {
                        card.scroll_showing(picker.highlighted, self.scrollers.picker.target(), s)
                    });
                if let Some(target) = target {
                    self.scroll_to_kind(ScrollKind::Picker, target);
                }
                self.update_layout();
                self.damage.mark(Damage::Pane);
            }
            PickerOutcome::Close => self.close_picker(),
            PickerOutcome::Add(city) => self.add_city(city, keyboard),
        }
    }

    /// The pointer moved to `(x, y)`.
    fn pointer_moved(&mut self, x: f32, y: f32, mods: WinModifiers) {
        self.pointer = Some((x, y));
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            if list.point_at(x, y) {
                self.mark_popup();
            }
            return;
        }
        let s = self.layout.scale;
        match self.press {
            Some(Press::Chip {
                event,
                start,
                x: from_x,
                y: from_y,
                ..
            }) => {
                let far = (x - from_x).abs().max((y - from_y).abs()) > DRAG_SLOP * s;
                if self.state.drag.is_some() || far {
                    self.state.drag = Some(DragView {
                        event,
                        start,
                        target: self.layout.day_at(x, y),
                        x,
                        y,
                    });
                    self.damage.mark(Damage::Pane);
                }
            }
            Some(Press::Block {
                event,
                start,
                x: from_x,
                y: from_y,
                resize,
                grab,
                ..
            }) => {
                let far = (x - from_x).abs().max((y - from_y).abs()) > DRAG_SLOP * s;
                if (self.state.time_drag.is_some() || far)
                    && let Some(timeline) = &self.layout.timeline
                    && let Some(stored) = self.data.event(event)
                {
                    let duration = stored.duration_minutes();
                    let at = timeline.time_at(x, y);
                    let (from, to) = if resize {
                        (start, snap(at).max(start.add_minutes(SNAP_MINUTES)))
                    } else {
                        let from = snap(at.add_minutes(-grab));
                        (from, from.add_minutes(duration))
                    };
                    let drag = Some(TimeDrag {
                        event,
                        start,
                        from,
                        to,
                        resize,
                    });
                    if self.state.time_drag != drag {
                        self.state.time_drag = drag;
                        self.damage.mark(Damage::Pane);
                    }
                }
            }
            Some(Press::Text(field)) => {
                if let Some(index) = self.field_index(field, x)
                    && let Some(text) = self
                        .editor
                        .as_mut()
                        .and_then(|open| open.editor.text_field_mut(field))
                    && text.move_to(index, true)
                {
                    self.damage.mark(Damage::Pane);
                }
            }
            Some(Press::AlarmText(field)) => {
                if let Some(index) = self.alarm_field_index(field, x)
                    && let Some(text) = self
                        .alarm_editor
                        .as_mut()
                        .and_then(|editor| editor.text_field_mut(field))
                    && text.move_to(index, true)
                {
                    self.damage.mark(Damage::Pane);
                }
            }
            Some(Press::ComposerText(field)) => {
                if let Some(index) = self.composer_index(field, x)
                    && let Some(text) = self.composer.text_field_mut(field)
                    && text.move_to(index, true)
                {
                    self.damage.mark(Damage::Pane);
                }
            }
            Some(Press::SearchText) => {
                if let Some(index) = self.search_index(x)
                    && let Some(picker) = self.picker.as_mut()
                    && picker.query.move_to(index, true)
                {
                    self.damage.mark(Damage::Pane);
                }
            }
            Some(Press::Switch) if self.switch.drag(x, switch::TRAVEL * s, s) => {
                self.mark_switch(self.switch.control);
            }
            Some(Press::Card {
                x: from_x,
                y: from_y,
            }) => {
                let far = (x - from_x).abs().max((y - from_y).abs()) > DRAG_SLOP * s;
                if self.card_drag.is_some() || far {
                    self.drag_card(x - from_x, y - from_y);
                }
            }
            _ => {}
        }
        // A card carried over the page hovers nothing under it.
        if self.state.drag.is_none() && self.state.time_drag.is_none() && self.card_drag.is_none() {
            let hover = self.layout.hit(x, y);
            self.set_hovered(hover);
            // In the picker, the city under the pointer is the one Enter adds.
            if let (Some(Hit::World(WorldHit::Result(index))), Some(picker)) =
                (hover, self.picker.as_mut())
                && picker.highlighted != index
            {
                picker.highlighted = index;
                self.damage.mark(Damage::Pane);
            }
        }
        let covered = self.on_card(x, y);
        let lights = &mut self.state.lights.state;
        let pointed = if covered {
            lights.on_pointer_leave()
        } else {
            lights.on_pointer_move(&self.layout.lights, x, y)
        };
        let changed = pointed | lights.on_alt_changed(mods.alt);
        self.lights_changed(changed);
    }

    fn pointer_left(&mut self) {
        self.pointer = None;
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            if list.highlight(None) {
                self.mark_popup();
            }
            return;
        }
        if self.state.drag.is_none() {
            self.set_hovered(None);
        }
        let changed = self.state.lights.state.on_pointer_leave();
        self.lights_changed(changed);
    }

    /// The main button went down at `(x, y)`; `double` when it is the second press of a
    /// double click.
    fn pressed(&mut self, x: f32, y: f32, mods: WinModifiers, double: bool) -> PointerAsk {
        self.pointer = Some((x, y));
        let mut ask = PointerAsk::default();
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            let now = Instant::now();
            let region = list.region();
            if list.press(x, y, false, now) {
                ask.capture = true;
                self.damage_area(region);
            } else {
                self.close_popup();
            }
            return ask;
        }
        let hit = self.layout.hit(x, y);
        // A double click is two presses on the same thing: not a click that changed the view
        // and a press on what the new view has there.
        let double = double && hit == self.last_press;
        self.last_press = hit;
        let timeline_view = self.layout.timeline.is_some();
        // A card carried over the window's buttons covers them.
        if !self.on_card(x, y) {
            let changed = self
                .state
                .lights
                .state
                .on_pointer_down(&self.layout.lights, x, y);
            self.lights_changed(changed);
        }
        if self.state.keyboard_focus.take().is_some() {
            self.damage = Damage::Full;
        }
        // Between its controls, the open card can be picked up and moved.
        if matches!(
            hit,
            Some(
                Hit::Editor(EditorHit::Card)
                    | Hit::Alarm(AlarmHit::Card)
                    | Hit::World(WorldHit::Card)
            )
        ) {
            self.press = Some(Press::Card { x, y });
            ask.capture = true;
            return ask;
        }
        if self.editor.is_some() {
            match hit {
                Some(Hit::Editor(target)) => {
                    ask.capture = self.editor_pressed(target, x, mods, double)
                }
                // The second press of the double click that opened the editor.
                _ if double => {}
                // A click outside only puts the editor away.
                _ => self.dismiss_editor(),
            }
            return ask;
        }
        if self.alarm_editor.is_some() {
            match hit {
                Some(Hit::Alarm(target @ AlarmHit::Field(_))) => {
                    ask.capture = self.alarm_editor_pressed(target, x, mods, double)
                }
                // The second press of the double click that opened the editor.
                _ if double => {}
                _ => self.dismiss_alarm_editor(),
            }
            return ask;
        }
        if self.picker.is_some() {
            match hit {
                Some(Hit::World(WorldHit::Search)) => {
                    self.search_pressed(x, mods, double);
                    ask.capture = true;
                }
                Some(target @ Hit::World(WorldHit::Result(_) | WorldHit::SearchClear)) => {
                    self.state.pressed = Some(target);
                    self.press = Some(Press::Control(target));
                    self.damage.mark(Damage::Pane);
                }
                // The second press of the double click that opened the picker.
                _ if double => {}
                // A click outside only puts the picker away.
                _ => self.close_picker(),
            }
            return ask;
        }
        self.state.pressed = hit;
        self.mark_hit(hit);
        match hit {
            // The sidebar and the days select on press, as on macOS.
            Some(Hit::Section(section)) => self.show_section(section),
            // Over the hours, a day's strip makes an event that lasts all day.
            Some(Hit::Day(day)) if double && timeline_view => self.new_all_day_event(day),
            Some(Hit::Day(day)) if double => self.new_event(day),
            Some(Hit::Slot(at)) if double => self.new_event_at(at),
            Some(Hit::Slot(at)) => self.select(at.date),
            Some(hit @ Hit::More(_)) if self.state.view == CalendarView::Week => {
                self.press = Some(Press::Control(hit));
            }
            Some(Hit::Day(day) | Hit::MiniDay(day) | Hit::More(day)) => self.select(day),
            Some(Hit::Block { event, start, day } | Hit::BlockEnd { event, start, day }) => {
                let resize = matches!(hit, Some(Hit::BlockEnd { .. }));
                let grab = self
                    .layout
                    .timeline
                    .as_ref()
                    .map_or(0, |timeline| start.minutes_until(timeline.time_at(x, y)));
                self.press = Some(Press::Block {
                    event,
                    start,
                    day,
                    x,
                    y,
                    resize,
                    grab,
                });
                ask.capture = true;
            }
            Some(Hit::Chip { event, start, day }) => {
                self.press = Some(Press::Chip {
                    event,
                    start,
                    day,
                    x,
                    y,
                });
                ask.capture = true;
            }
            Some(Hit::Timer(TimerHit::Composer(
                field @ (ComposerField::Duration | ComposerField::Label),
            ))) => {
                self.composer_pressed(field, x, mods, double);
                ask.capture = true;
            }
            Some(hit) => {
                if let Hit::Nav(button) = hit {
                    self.state.nav.pressed = Some(button);
                }
                self.press = Some(Press::Control(hit));
            }
            None => {}
        }
        ask
    }

    /// A press on the editor's card; returns whether the pointer is to be captured.
    fn editor_pressed(
        &mut self,
        target: EditorHit,
        x: f32,
        mods: WinModifiers,
        double: bool,
    ) -> bool {
        let field = match target {
            EditorHit::Card => return false,
            EditorHit::Field(field) => field,
        };
        if let Some(popup_id) = match field {
            EditorField::Repeat => Some(CalendarPopup::Repeat),
            EditorField::Alert => Some(CalendarPopup::Alert),
            EditorField::Calendar => Some(CalendarPopup::Calendar),
            _ => None,
        } {
            if let Some(open) = self.editor.as_mut() {
                open.editor.focus_on(field);
            }
            self.open_popup(popup_id, Some((x, self.pointer.map_or(0.0, |p| p.1))));
            return true;
        }
        let index = self.field_index(field, x);
        let Some(open) = self.editor.as_mut() else {
            return false;
        };
        open.editor.focus_on(field);
        let capture = if let Some(text) = open.editor.text_field_mut(field) {
            match index {
                Some(index) if double => text.select_word(index),
                Some(index) => {
                    text.move_to(index, mods.shift);
                }
                None => {}
            }
            self.press = Some(Press::Text(field));
            true
        } else if field == EditorField::AllDay {
            let on = open.editor.all_day;
            self.switch.press(Toggle::AllDay, on, Some(x));
            self.press = Some(Press::Switch);
            true
        } else {
            self.state.pressed = Some(Hit::Editor(target));
            self.press = Some(Press::Control(Hit::Editor(target)));
            false
        };
        let card = self.open_card();
        self.update_layout();
        self.repaint_card(card);
        capture
    }

    /// The main button was let go at `(x, y)`.
    fn released(&mut self, x: f32, y: f32) -> PointerAsk {
        self.pointer = Some((x, y));
        let mut ask = PointerAsk::default();
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            let release = list.release(x, y, Instant::now());
            ask.release = true;
            self.apply_popup_release(release);
            return ask;
        }
        let press = self.press.take();
        if self.state.nav.pressed.take().is_some() {
            self.damage.mark(Damage::Pane);
        }
        if let Some(was) = self.state.pressed.take() {
            self.mark_hit(Some(was));
        }
        let hit = self.layout.hit(x, y);
        match press {
            Some(Press::Chip {
                event, start, day, ..
            }) => {
                ask.release = true;
                match self.state.drag.take() {
                    Some(drag) => {
                        self.damage.mark(Damage::Pane);
                        if let Some(target) = drag.target
                            && target != day
                        {
                            self.move_event(event, target.to_days() - day.to_days());
                            self.select(target);
                        }
                    }
                    None => self.open_event(event, start, day),
                }
            }
            Some(Press::Block {
                event, start, day, ..
            }) => {
                ask.release = true;
                match self.state.time_drag.take() {
                    Some(drag) => {
                        self.damage.mark(Damage::Pane);
                        let end = self
                            .data
                            .event(event)
                            .map_or(start, |stored| start.add_minutes(stored.duration_minutes()));
                        if drag.from != start || drag.to != end {
                            self.shift_event(
                                event,
                                start.minutes_until(drag.from),
                                end.minutes_until(drag.to),
                            );
                            self.select(drag.from.date);
                        }
                    }
                    None => self.open_event(event, start, day),
                }
            }
            Some(
                Press::Text(_) | Press::AlarmText(_) | Press::ComposerText(_) | Press::SearchText,
            ) => ask.release = true,
            Some(Press::Card { .. }) => {
                ask.release = true;
                self.drop_card();
            }
            Some(Press::Switch) if self.switch.control == Some(Toggle::Snooze) => {
                ask.release = true;
                let decided = self.switch.release();
                let over = hit == Some(Hit::Alarm(AlarmHit::Field(AlarmField::Snooze)));
                self.with_alarm_editor(|editor, _| {
                    let flip = match decided {
                        Some(on) => on != editor.snooze,
                        None => over,
                    };
                    if flip {
                        editor.set_snooze(!editor.snooze);
                    }
                    EditorOutcome::Redraw
                });
            }
            Some(Press::Switch) => {
                ask.release = true;
                // A drag decides by where the knob was let go; a click flips it.
                let decided = self.switch.release();
                let over = hit == Some(Hit::Editor(EditorHit::Field(EditorField::AllDay)));
                self.with_editor(|editor, _| {
                    let flip = match decided {
                        Some(on) => on != editor.all_day,
                        None => over,
                    };
                    if flip {
                        editor.set_all_day(!editor.all_day);
                    }
                    EditorOutcome::Redraw
                });
            }
            Some(Press::Control(pressed)) if hit == Some(pressed) => self.activate(pressed),
            Some(Press::Control(_)) => {}
            None => {
                if self.state.lights.state.is_capturing() {
                    let update = self
                        .state
                        .lights
                        .state
                        .on_pointer_up(&self.layout.lights, x, y);
                    self.lights_changed(update.dirty);
                    ask.chrome = update.action;
                }
            }
        }
        self.rehover();
        ask
    }

    /// The pointer was taken away mid-press (another window, Alt+Tab).
    fn press_cancelled(&mut self) {
        self.press = None;
        self.drop_card();
        self.switch.cancel();
        self.state.nav.pressed = None;
        let dragged = self.state.drag.take().is_some() | self.state.time_drag.take().is_some();
        if dragged || self.state.pressed.take().is_some() {
            self.damage = Damage::Full;
        }
        let changed = self.state.lights.state.on_pointer_leave();
        self.lights_changed(changed);
    }

    /// A wheel notch (`delta` 1 is one notch). Up and down, it scrolls what is under the
    /// pointer or turns the page; `sideways` (a tilted wheel, or Shift), with `delta` > 0
    /// going later, it turns the page in every view.
    fn wheel(&mut self, x: f32, y: f32, delta: f32, sideways: bool) {
        if delta == 0.0 {
            return;
        }
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            if !sideways && list.scroll_by(-delta * WHEEL_STEP) {
                self.mark_popup();
            }
            return;
        }
        if self.state.drag.is_some() || self.state.time_drag.is_some() || self.card_drag.is_some() {
            return;
        }
        match self.section {
            Section::Alarms => return self.alarms_wheel(x, y, delta, sideways),
            Section::Timer | Section::Stopwatch | Section::WorldClock => {
                return self.clocks_wheel(x, y, delta, sideways);
            }
            Section::Calendar => {}
        }
        if self.editor.is_some() {
            // Over a date or a time, the wheel steps it; chooser pop-ups only scroll when open.
            if let Some(Hit::Editor(EditorHit::Field(field))) = self.layout.hit(x, y)
                && matches!(
                    field,
                    EditorField::StartDate
                        | EditorField::StartTime
                        | EditorField::EndDate
                        | EditorField::EndTime
                )
            {
                self.with_editor(|editor, _| {
                    if editor.text_field(field).is_some() {
                        editor.focus_on(field);
                    }
                    if editor.step(field, delta > 0.0) {
                        EditorOutcome::Redraw
                    } else {
                        EditorOutcome::Kept
                    }
                });
            }
            return;
        }
        if self.layout.has_agenda && self.layout.agenda.contains(x, y) && !sideways {
            self.scroll_by_kind(ScrollKind::Agenda, -delta * WHEEL_STEP);
            return;
        }
        let over_mini = x < self.layout.pane.x
            && y >= self.layout.mini.title.y
            && y < self.layout.mini.days[41].1.bottom();
        if !over_mini && !self.layout.grid.contains(x, y) {
            return;
        }
        if !over_mini && !sideways && self.layout.timeline.is_some() {
            self.scroll_hours(-delta * WHEEL_STEP);
            return;
        }
        // A notch turns one period; a touchpad's small steps add up to one.
        self.wheel += if sideways { -delta } else { delta };
        if self.wheel.abs() < 1.0 {
            return;
        }
        let by = if self.wheel > 0.0 { -1 } else { 1 };
        self.wheel = 0.0;
        if over_mini {
            self.turn_mini(by);
        } else {
            self.turn(by);
        }
    }

    /// The wheel in the Alarms section: over the editor's time it steps it; else it scrolls the
    /// alarms.
    fn alarms_wheel(&mut self, x: f32, y: f32, delta: f32, sideways: bool) {
        if self.alarm_editor.is_some() {
            if let Some(Hit::Alarm(AlarmHit::Field(AlarmField::Time))) = self.layout.hit(x, y) {
                self.with_alarm_editor(|editor, _| {
                    editor.focus_on(AlarmField::Time);
                    if editor.step(AlarmField::Time, delta > 0.0) {
                        EditorOutcome::Redraw
                    } else {
                        EditorOutcome::Kept
                    }
                });
            }
            return;
        }
        if !sideways
            && self
                .layout
                .alarms
                .as_ref()
                .is_some_and(|list| list.area.contains(x, y))
        {
            self.scroll_by_kind(ScrollKind::Alarms, -delta * WHEEL_STEP);
        }
    }

    /// The wheel in the Timer, Stopwatch and World Clock sections: it scrolls the list under
    /// the pointer; over the timer's duration a notch is a minute more or less.
    fn clocks_wheel(&mut self, x: f32, y: f32, delta: f32, sideways: bool) {
        if sideways {
            return;
        }
        let by = -delta * WHEEL_STEP;
        if self.picker.is_some() {
            let over_list = self
                .layout
                .world
                .as_ref()
                .and_then(|world| world.picker.as_ref())
                .is_some_and(|card| card.list.contains(x, y));
            if over_list {
                self.scroll_by_kind(ScrollKind::Picker, by);
            }
            return;
        }
        let duration = Some(Hit::Timer(TimerHit::Composer(ComposerField::Duration)));
        if self.section == Section::Timer && self.layout.hit(x, y) == duration {
            // A touchpad's small steps add up to a notch.
            self.wheel += delta;
            if self.wheel.abs() >= 1.0 {
                self.composer.step(self.wheel > 0.0);
                self.wheel = 0.0;
                self.damage.mark(Damage::Pane);
            }
            return;
        }
        if self
            .clock_list()
            .is_some_and(|(area, _)| area.contains(x, y))
        {
            self.scroll_clock_list(by);
        }
    }

    /// The list the Timer, Stopwatch or World Clock section scrolls: where it is (pixels) and
    /// how far it can scroll (DIPs).
    fn clock_list(&self) -> Option<(RectF, f32)> {
        match self.section {
            Section::Timer => self
                .layout
                .timers
                .as_ref()
                .map(|list| (list.area, list.max_scroll)),
            Section::Stopwatch => self
                .layout
                .stopwatch
                .as_ref()
                .map(|watch| (watch.laps, watch.max_scroll)),
            Section::WorldClock => self
                .layout
                .world
                .as_ref()
                .map(|list| (list.area, list.max_scroll)),
            _ => None,
        }
    }

    /// Scrolls the section's list by `by` DIPs.
    fn scroll_clock_list(&mut self, by: f32) {
        let kind = match self.section {
            Section::Timer => ScrollKind::Timers,
            Section::Stopwatch => ScrollKind::Laps,
            Section::WorldClock => ScrollKind::World,
            _ => return,
        };
        self.scroll_by_kind(kind, by);
    }

    /// Page Up and Page Down scroll the section's list by what shows of it, Home and End to
    /// its ends; up and down by a line where they do not move the keyboard.
    fn page_clock_list(&mut self, key: u16) {
        let Some((area, max)) = self.clock_list() else {
            return;
        };
        let page = (area.height / self.layout.scale - LAP_H).max(LAP_H);
        let by = match key {
            vk::PAGE_UP => -page,
            vk::PAGE_DOWN => page,
            vk::HOME => -max,
            vk::END => max,
            vk::UP => -LAP_H,
            _ => LAP_H,
        };
        self.scroll_clock_list(by);
    }

    /// Tab's next (or previous) stop among the window's controls.
    fn focus_step(&mut self, back: bool) {
        let order = self.layout.focus_order();
        if order.is_empty() {
            return;
        }
        let n = order.len();
        let at = self
            .state
            .keyboard_focus
            .and_then(|hit| order.iter().position(|&stop| stop == hit));
        let next = match (at, back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.state.keyboard_focus = Some(order[next]);
        // An alarm scrolled out of sight comes into it.
        if let Hit::Alarm(AlarmHit::Row(id) | AlarmHit::Switch(id)) = order[next] {
            let row = self.layout.rect_of(Hit::Alarm(AlarmHit::Row(id)));
            self.reveal_alarm(row);
        }
        // So does a timer or a city.
        if matches!(order[next], Hit::Timer(_) | Hit::World(_)) {
            self.reveal_card(order[next]);
        }
        // An event scrolled out of the hours comes into them.
        if let Hit::Block { event, start, .. } = order[next] {
            let place = self
                .layout
                .timeline
                .as_ref()
                .and_then(|timeline| timeline.block(event, start));
            self.reveal(place);
        }
        // An agenda row scrolled out of sight comes into it.
        if let Some(row) = self.layout.rect_of(order[next])
            && matches!(order[next], Hit::Agenda { .. })
        {
            let view = self.layout.agenda_view;
            let shift = if row.y < view.y {
                row.y - view.y
            } else if row.bottom() > view.bottom() {
                row.bottom() - view.bottom()
            } else {
                0.0
            };
            if shift != 0.0 {
                let target = self.scrollers.agenda.offset() + shift / self.layout.scale;
                self.scroll_to_kind(ScrollKind::Agenda, target);
            }
        }
        self.damage = Damage::Full;
    }

    fn key(&mut self, key: u16, mods: WinModifiers) {
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            let mut changed = false;
            let mut release = PopupRelease::Keep;
            match key {
                vk::UP => changed = list.step_highlight(false),
                vk::DOWN => changed = list.step_highlight(true),
                vk::HOME | vk::PAGE_UP => changed = list.step_to_edge(false),
                vk::END | vk::PAGE_DOWN => changed = list.step_to_edge(true),
                vk::ENTER | vk::SPACE => {
                    release = list
                        .highlighted()
                        .map_or(PopupRelease::Dismiss, PopupRelease::Choose);
                }
                vk::ESCAPE | vk::TAB => release = PopupRelease::Dismiss,
                _ => {}
            }
            if changed {
                if let Some(list) = self.popup.as_ref()
                    && list.id == CalendarPopup::Sound
                    && let Some(index) = list.highlighted()
                    && !cfg!(test)
                {
                    let sound = (index as u8 + 1).clamp(1, ALARM_SOUNDS);
                    crate::alerts::preview(sound);
                }
                self.mark_popup();
            }
            self.apply_popup_release(release);
            return;
        }
        self.kick_from_keyboard(key);
        if let Some(open) = &self.editor {
            let chooser = match open.editor.focus {
                EditorField::Repeat => Some(CalendarPopup::Repeat),
                EditorField::Alert => Some(CalendarPopup::Alert),
                EditorField::Calendar => Some(CalendarPopup::Calendar),
                _ => None,
            };
            if let Some(id) = chooser
                && matches!(key, vk::SPACE | vk::DOWN | vk::UP)
            {
                self.open_popup(id, None);
                return;
            }
            // The editor takes every key while it is open.
            self.with_editor(|editor, clipboard| editor.key(key, mods, clipboard));
            return;
        }
        if let Some(editor) = &self.alarm_editor {
            if editor.focus == AlarmField::Sound && matches!(key, vk::SPACE | vk::DOWN | vk::UP) {
                self.open_popup(CalendarPopup::Sound, None);
                return;
            }
            self.with_alarm_editor(|editor, clipboard| editor.key(key, mods, clipboard));
            return;
        }
        if self.picker.is_some() {
            // The picker takes every key while it is open; Tab stays in its search.
            if key != vk::TAB
                && let Some(picker) = self.picker.as_mut()
            {
                let outcome = picker.key(key, mods, &mut self.clipboard);
                self.picker_outcome(outcome, true);
            }
            return;
        }
        match self.section {
            Section::Alarms => return self.alarms_key(key, mods),
            Section::Timer => return self.timers_key(key, mods),
            Section::Stopwatch => return self.stopwatch_key(key, mods),
            Section::WorldClock => return self.world_key(key, mods),
            Section::Calendar => {}
        }
        let selected = self.state.selected;
        match key {
            vk::TAB => self.focus_step(mods.shift),
            vk::ESCAPE => {
                let had_focus = self.state.keyboard_focus.take().is_some();
                if had_focus {
                    self.damage = Damage::Full;
                }
            }
            vk::ENTER | vk::SPACE => {
                if let Some(hit) = self.state.keyboard_focus {
                    self.activate(hit);
                } else if key == vk::ENTER && self.state.view == CalendarView::Year {
                    // The year opens the selected day.
                    self.switch_view(CalendarView::Day, selected, None);
                } else if key == vk::ENTER {
                    // The day's first event, or a new one on an empty day.
                    match self.agenda.first().copied() {
                        Some(first) => self.open_event(first.event, first.start, selected),
                        None => self.new_event(selected),
                    }
                }
            }
            vk::DELETE | vk::BACKSPACE => match self.state.keyboard_focus {
                Some(Hit::Agenda { event, start } | Hit::Block { event, start, .. }) => {
                    self.delete_event(event, start);
                }
                Some(Hit::Chip { event, start, .. }) if self.layout.timeline.is_some() => {
                    self.delete_event(event, start);
                }
                _ => {}
            },
            vk::LEFT if mods.ctrl || mods.alt => self.turn(-1),
            vk::RIGHT if mods.ctrl || mods.alt => self.turn(1),
            vk::PAGE_UP => self.turn(-1),
            vk::PAGE_DOWN => self.turn(1),
            vk::LEFT => self.select(selected.add_days(-1)),
            vk::RIGHT => self.select(selected.add_days(1)),
            // Over the hours, up and down scroll them; a week away is Page Up and Page Down.
            vk::UP if self.layout.timeline.is_some() => self.scroll_hours(-HOUR_STEP),
            vk::DOWN if self.layout.timeline.is_some() => self.scroll_hours(HOUR_STEP),
            vk::UP => self.select(selected.add_days(-7)),
            vk::DOWN => self.select(selected.add_days(7)),
            vk::HOME => self.select(period_start(
                self.state.view,
                selected,
                self.state.week_start,
            )),
            vk::END => {
                let start = period_start(self.state.view, selected, self.state.week_start);
                self.select(start.add_days(period_days(self.state.view, start) - 1));
            }
            KEY_N if mods.ctrl => self.new_event(selected),
            KEY_T if !mods.ctrl && !mods.alt => self.go_today(),
            _ if mods.ctrl && (KEY_1..KEY_1 + 4).contains(&key) => {
                self.show_view(VIEWS[usize::from(key - KEY_1)]);
            }
            _ => {}
        }
    }

    /// A button pressed from the keyboard (Space, or Enter on a focused control) bounces, as a
    /// click would swell it.
    fn kick_from_keyboard(&mut self, key: u16) {
        if key != vk::SPACE && key != vk::ENTER {
            return;
        }
        let hit = if let Some(open) = &self.editor {
            let field = open.editor.focus;
            (key == vk::SPACE && open.editor.text_field(field).is_none())
                .then_some(Hit::Editor(EditorHit::Field(field)))
        } else if let Some(editor) = &self.alarm_editor {
            let field = editor.focus;
            (key == vk::SPACE && editor.text_field(field).is_none())
                .then_some(Hit::Alarm(AlarmHit::Field(field)))
        } else {
            // A button that bounces as it turns something on or off bounces once, as it acts.
            self.state.keyboard_focus.filter(|&hit| !bounces(hit))
        };
        if let Some(hit) = hit.filter(|&hit| animates(hit)) {
            self.buttons.kick(button_key(hit));
        }
    }

    /// What to repaint while `hit`'s button moves: the button with room for its swell, its
    /// shadow and the surroundings its glass bends in. On an editor's card that is only part of
    /// the card, whose own pane of glass the scene keeps and copies back.
    fn button_area(&self, hit: Hit) -> Option<RectF> {
        let rect = match hit {
            Hit::Editor(EditorHit::Field(field)) => self.layout.editor.as_ref()?.field(field)?,
            Hit::Alarm(AlarmHit::Field(field)) => {
                self.layout.alarms.as_ref()?.editor.as_ref()?.field(field)?
            }
            _ => self.layout.rect_of(hit)?,
        };
        Some(inflate(rect, 20.0 * self.layout.scale))
    }

    /// Whether anything moves under the cards (a glide, a fade, a slide, a zoom, a card growing
    /// open): then the open card's pane of glass is drawn afresh, not copied back.
    fn backdrop_moves(&self) -> bool {
        self.card_pop.is_some()
            || self.selection.is_moving()
            || self.mini_selection.is_moving()
            || !self.fades.is_empty()
            || self.mini_slide.is_some()
            || self.slide.is_some()
            || self.zoom.is_some()
    }

    /// Starts `rect` of the window, as it is now, fading out over what replaces it (in place of
    /// a fade of the same kind still running).
    fn begin_fade(&mut self, kind: FadeKind, rect: RectF) {
        self.fades.retain(|fade| fade.kind != kind);
        if self.reduced_motion() {
            return;
        }
        let Some((pixels, region)) = self.snapshot_of(rect) else {
            return;
        };
        self.fades.push(Fade {
            kind,
            pixels,
            region,
            progress: 0.0,
            velocity: 0.0,
            last: None,
        });
    }

    /// The frame's pixels inside `rect`, when the frame has been drawn.
    fn snapshot_of(&self, rect: RectF) -> Option<(Vec<u32>, Region)> {
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        if self.frame.len() != w * h || w == 0 {
            return None;
        }
        let x0 = (rect.x.floor().max(0.0) as usize).min(w);
        let y0 = (rect.y.floor().max(0.0) as usize).min(h);
        let x1 = (rect.right().ceil().max(0.0) as usize).min(w);
        let y1 = (rect.bottom().ceil().max(0.0) as usize).min(h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut pixels = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for row in y0..y1 {
            pixels.extend_from_slice(&self.frame[row * w + x0..row * w + x1]);
        }
        Some((pixels, (x0, y0, x1 - x0, y1 - y0)))
    }

    /// The selected day's tile and circle glide to the day selected; the fades run out.
    fn step_marks(&mut self, now: Instant) {
        let s = self.layout.scale;
        let selected = self.state.selected;
        let calendar = self.section == Section::Calendar;
        let month = (calendar && self.state.view == CalendarView::Month && self.slide.is_none())
            .then(|| self.layout.cell(selected))
            .flatten()
            .map(|cell| (selected, inset_rect(cell, (2.0 * s).round())));
        let mini = (calendar && self.mini_slide.is_none())
            .then(|| {
                self.layout
                    .mini
                    .days
                    .iter()
                    .find(|(day, _)| *day == selected)
            })
            .flatten()
            .map(|&(day, cell)| (day, mini_circle(cell, s)));
        for (glide, mark) in [
            (&mut self.selection, month),
            (&mut self.mini_selection, mini),
        ] {
            let before = glide.drawn();
            glide.aim(mark);
            if glide.step(now) {
                for rect in [before, glide.drawn()].into_iter().flatten() {
                    let rect = inflate(rect, 2.0 * s);
                    self.area = Some(self.area.map_or(rect, |area| union(area, rect)));
                }
            }
        }
        if !self.fades.is_empty() {
            for fade in &mut self.fades {
                // What it fades over is drawn already: only the fade is laid again.
                let rect = fade.rect();
                self.overlay = Some(self.overlay.map_or(rect, |area| union(area, rect)));
                let _ = fade.step(now);
            }
            self.fades
                .retain(|fade| (1.0 - fade.progress).abs() > 0.002 || fade.velocity.abs() > 0.02);
        }
    }

    /// Adds `rect` to what is repainted next.
    fn damage_area(&mut self, rect: RectF) {
        self.area = Some(self.area.map_or(rect, |area| union(area, rect)));
    }

    /// Adds `rect` to what is shown again next, where only what moves over the page changed:
    /// it is laid over the page as drawn.
    fn compose_area(&mut self, rect: RectF) {
        self.overlay = Some(self.overlay.map_or(rect, |area| union(area, rect)));
    }

    /// The strip of the sidebar its gliding pills cover, `before` and `after` a step; `None`
    /// while the selection has no place yet.
    fn pill_band(&self, before: SidebarMotion, after: SidebarMotion) -> Option<RectF> {
        let model = self.layout.section_rows.first()?.rect;
        let (mut top, mut bottom) = (f32::MAX, f32::MIN);
        for motion in [before, after] {
            let selection = motion.selection_y?;
            let hover = (motion.hover_alpha > 0.0).then_some(motion.hover_y);
            for y in std::iter::once(selection).chain(hover) {
                (top, bottom) = (top.min(y), bottom.max(y));
            }
        }
        // A label turns white as a pill covers any of its row: the rows a pill touches are
        // drawn whole.
        let half = model.height * 1.5 + 2.0 * self.layout.scale;
        Some(RectF::new(
            0.0,
            top - half,
            self.layout.pane.x,
            bottom - top + 2.0 * half,
        ))
    }

    /// The window right of the sidebar, as `Damage::Pane` repaints it.
    fn pane_rect(&self) -> RectF {
        let (w, h, _) = self.size;
        let x = self.layout.pane.x.floor().max(0.0);
        RectF::new(x, 0.0, (w as f32 - x).max(0.0), h as f32)
    }

    /// A key in the Alarms section, with no editor open.
    fn alarms_key(&mut self, key: u16, mods: WinModifiers) {
        let focus = self.state.keyboard_focus;
        let focused_alarm = match focus {
            Some(Hit::Alarm(AlarmHit::Row(id) | AlarmHit::Switch(id))) => Some(id),
            _ => None,
        };
        match key {
            vk::TAB => self.focus_step(mods.shift),
            vk::ESCAPE if self.state.keyboard_focus.take().is_some() => {
                self.damage = Damage::Full;
            }
            vk::ENTER | vk::SPACE => match focus {
                Some(hit) => self.activate(hit),
                None if key == vk::ENTER => self.new_alarm(),
                None => {}
            },
            vk::DELETE | vk::BACKSPACE => {
                if let Some(id) = focused_alarm {
                    self.delete_alarm(id);
                }
            }
            // Up and down go from alarm to alarm.
            vk::UP | vk::DOWN => {
                let rows: Vec<ItemId> = self
                    .layout
                    .alarms
                    .as_ref()
                    .map(|list| list.rows.iter().map(|row| row.id).collect())
                    .unwrap_or_default();
                if rows.is_empty() {
                    return;
                }
                let at = focused_alarm.and_then(|id| rows.iter().position(|&row| row == id));
                let next = match (at, key == vk::DOWN) {
                    (Some(i), true) => (i + 1).min(rows.len() - 1),
                    (Some(i), false) => i.saturating_sub(1),
                    (None, true) => 0,
                    (None, false) => rows.len() - 1,
                };
                let hit = Hit::Alarm(AlarmHit::Row(rows[next]));
                self.state.keyboard_focus = Some(hit);
                let row = self.layout.rect_of(hit);
                self.reveal_alarm(row);
                self.damage = Damage::Full;
            }
            vk::PAGE_UP | vk::PAGE_DOWN | vk::HOME | vk::END => {
                let Some(list) = self.layout.alarms.as_ref() else {
                    return;
                };
                let page =
                    (list.area.height / self.layout.scale - alarms::ROW_H).max(alarms::ROW_H);
                let max = list.max_scroll;
                let by = match key {
                    vk::PAGE_UP => -page,
                    vk::PAGE_DOWN => page,
                    vk::HOME => -max,
                    _ => max,
                };
                self.scroll_by_kind(ScrollKind::Alarms, by);
            }
            KEY_N if mods.ctrl => self.new_alarm(),
            _ => {}
        }
    }

    /// A key in the Timer section. In the duration or the name, the field takes it; Enter
    /// starts the timer, and up and down step the duration by a minute.
    fn timers_key(&mut self, key: u16, mods: WinModifiers) {
        let focus = self.state.keyboard_focus;
        if let Some(Hit::Timer(TimerHit::Composer(
            field @ (ComposerField::Duration | ComposerField::Label),
        ))) = focus
        {
            match key {
                vk::TAB => self.focus_step(mods.shift),
                vk::ESCAPE => {
                    self.state.keyboard_focus = None;
                    self.damage = Damage::Full;
                }
                vk::ENTER => self.start_composed(),
                vk::UP | vk::DOWN if field == ComposerField::Duration => {
                    self.composer.step(key == vk::UP);
                    self.damage.mark(Damage::Pane);
                }
                _ => {
                    if self.composer.key(field, key, mods, &mut self.clipboard)
                        != FieldEvent::Ignored
                    {
                        self.damage.mark(Damage::Pane);
                    }
                }
            }
            return;
        }
        let focused_timer = match focus {
            Some(Hit::Timer(TimerHit::Primary(id) | TimerHit::Row(id))) => Some((id, false)),
            Some(Hit::Timer(TimerHit::Secondary(id))) => Some((id, true)),
            _ => None,
        };
        match key {
            vk::TAB => self.focus_step(mods.shift),
            vk::ESCAPE if self.state.keyboard_focus.take().is_some() => {
                self.damage = Damage::Full;
            }
            vk::ENTER | vk::SPACE => match focus {
                Some(hit) => self.activate(hit),
                None if key == vk::ENTER => self.focus_composer(),
                None => {}
            },
            vk::DELETE | vk::BACKSPACE => {
                if let Some((id, _)) = focused_timer {
                    self.delete_timer(id);
                }
            }
            // Up and down go from timer to timer, on the same button.
            vk::UP | vk::DOWN => {
                let rows: Vec<ItemId> = self.data.timers.iter().map(|timer| timer.id).collect();
                let at = focused_timer.map(|(id, _)| id);
                if let Some(next) = next_row(&rows, at, key == vk::DOWN) {
                    let hit = Hit::Timer(if focused_timer.is_some_and(|(_, other)| other) {
                        TimerHit::Secondary(next)
                    } else {
                        TimerHit::Primary(next)
                    });
                    self.state.keyboard_focus = Some(hit);
                    self.reveal_card(hit);
                    self.damage = Damage::Full;
                }
            }
            vk::PAGE_UP | vk::PAGE_DOWN | vk::HOME | vk::END => self.page_clock_list(key),
            KEY_N if mods.ctrl => self.focus_composer(),
            _ => {}
        }
    }

    /// A key in the Stopwatch section: Space (or Enter) starts and stops it, L marks a lap,
    /// Delete resets it once stopped; up and down scroll the laps.
    fn stopwatch_key(&mut self, key: u16, mods: WinModifiers) {
        let focus = self.state.keyboard_focus;
        let running = self.data.stopwatch.is_running();
        match key {
            vk::TAB => self.focus_step(mods.shift),
            vk::ESCAPE if self.state.keyboard_focus.take().is_some() => {
                self.damage = Damage::Full;
            }
            vk::ENTER | vk::SPACE => {
                self.activate(focus.unwrap_or(Hit::Stopwatch(StopwatchHit::Right)));
            }
            KEY_L if running && !mods.ctrl && !mods.alt => {
                self.stopwatch_activate(StopwatchHit::Left);
            }
            vk::DELETE | vk::BACKSPACE if !running && has_current_lap(&self.data.stopwatch) => {
                self.stopwatch_activate(StopwatchHit::Left);
            }
            vk::UP | vk::DOWN | vk::PAGE_UP | vk::PAGE_DOWN | vk::HOME | vk::END => {
                self.page_clock_list(key);
            }
            _ => {}
        }
    }

    /// A key in the World Clock section: up and down go from city to city, Delete takes one
    /// away, Enter or Ctrl+N finds one to add.
    fn world_key(&mut self, key: u16, mods: WinModifiers) {
        let focus = self.state.keyboard_focus;
        let focused_city = match focus {
            Some(Hit::World(WorldHit::Row(id) | WorldHit::Remove(id))) => Some(id),
            _ => None,
        };
        match key {
            vk::TAB => self.focus_step(mods.shift),
            vk::ESCAPE if self.state.keyboard_focus.take().is_some() => {
                self.damage = Damage::Full;
            }
            vk::ENTER | vk::SPACE => match focus {
                Some(Hit::World(WorldHit::Row(_))) => {}
                Some(hit) => self.activate(hit),
                None if key == vk::ENTER => self.open_picker(),
                None => {}
            },
            vk::DELETE | vk::BACKSPACE => {
                if let Some(id) = focused_city {
                    self.remove_city(id);
                }
            }
            vk::UP | vk::DOWN => {
                let rows: Vec<ItemId> = self
                    .data
                    .world_clocks
                    .iter()
                    .map(|clock| clock.id)
                    .collect();
                if let Some(next) = next_row(&rows, focused_city, key == vk::DOWN) {
                    let hit = Hit::World(WorldHit::Row(next));
                    self.state.keyboard_focus = Some(hit);
                    self.reveal_card(hit);
                    self.damage = Damage::Full;
                }
            }
            vk::PAGE_UP | vk::PAGE_DOWN | vk::HOME | vk::END => self.page_clock_list(key),
            KEY_N if mods.ctrl => self.open_picker(),
            _ => {}
        }
    }

    fn typed(&mut self, ch: char) {
        if let Some(list) = self.popup.as_mut().filter(|list| list.is_open()) {
            if list.type_to(ch) {
                self.mark_popup();
            }
            return;
        }
        if self.alarm_editor.is_some() {
            self.with_alarm_editor(|editor, _| editor.char(ch));
            return;
        }
        if let Some(picker) = self.picker.as_mut() {
            let outcome = picker.char(ch);
            self.picker_outcome(outcome, true);
            return;
        }
        if self.section == Section::Timer {
            if let Some(Hit::Timer(TimerHit::Composer(field))) = self.state.keyboard_focus
                && self.composer.char(field, ch) != FieldEvent::Ignored
            {
                self.damage.mark(Damage::Pane);
            }
            return;
        }
        self.with_editor(|editor, _| editor.char(ch));
    }

    fn resize(&mut self, size: (u32, u32, f32)) {
        self.size = size;
        // The leaving page was laid out for the old size, as was a card or pop-up on its way.
        self.popup = None;
        self.slide = None;
        self.card_pop = None;
        self.card_drag = None;
        self.scene.let_card_page_go();
        self.mini_slide = None;
        self.refresh();
        self.sidebar.snap(&self.layout);
        self.state.sidebar = self.sidebar.motion();
        self.damage = Damage::Full;
    }

    fn set_focused(&mut self, focused: bool) {
        self.state.focused = focused;
        let changed = self.state.lights.state.on_focus_changed(focused);
        self.lights_changed(changed);
    }

    /// Retargets the traffic light springs after their state changed.
    fn lights_changed(&mut self, changed: bool) {
        if changed {
            if self.reduced_motion() {
                self.lights_anim = ChromeAnimation::from_state(&self.state.lights.state);
                self.lights_tick = None;
            } else {
                self.lights_anim.sync_targets(&self.state.lights.state);
            }
            self.state.lights.anim = self.lights_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
    }

    /// Advances every spring to now and marks what moved.
    fn step_motion(&mut self, now: Instant) {
        let dt = self
            .lights_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        if self.lights_anim.step(dt) {
            self.state.lights.anim = self.lights_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
        self.lights_tick = self.lights_anim.is_animating().then_some(now);
        // The switch lets go of its control as it comes to rest: its last frame repaints it too.
        let moving = self.switch.control;
        let on = match self.switch.control {
            Some(Toggle::AllDay) => self.editor.as_ref().map(|open| open.editor.all_day),
            Some(Toggle::Snooze) => self.alarm_editor.as_ref().map(|editor| editor.snooze),
            Some(Toggle::Alarm(id)) => self
                .data
                .alarm(id)
                .map(|alarm| alarm.is_active(&self.runtime)),
            None => None,
        };
        if self.switch.step(now, on) {
            self.mark_switch(moving);
        }
        self.state.switch_motion = self.switch.motion();
        let before = self.sidebar.motion();
        if self.sidebar.step(now, &self.layout) {
            // Only the strip the pills glide over is drawn again, not the whole sidebar.
            match self.pill_band(before, self.sidebar.motion()) {
                Some(band) => self.damage_area(band),
                None => self.damage.mark(Damage::Sidebar),
            }
        }
        self.state.sidebar = self.sidebar.motion();
        if let Some(slide) = &mut self.slide {
            if !slide.step(now) {
                self.slide = None;
            }
            self.damage.mark(Damage::Pane);
        }
        if let Some(zoom) = &mut self.zoom {
            if !zoom.step(now) {
                self.zoom = None;
            }
            // The new page under it is drawn: only the old one moves.
            self.compose_area(self.pane_rect());
        }
        self.step_buttons(now);
        if let Some(slide) = &mut self.mini_slide {
            let moving = ease_to_one(
                &mut slide.progress,
                &mut slide.velocity,
                &mut slide.last,
                now,
                SlideState::STIFFNESS,
            );
            if !moving {
                self.mini_slide = None;
            }
            self.damage_area(inflate(mini_bounds(&self.layout.mini), 4.0));
        }
        self.step_marks(now);
        if let Some(pop) = &mut self.card_pop {
            let s = self.layout.scale;
            let before = pop.bounds(s);
            let moving = pop.step(now);
            let area = union(before, pop.bounds(s));
            let (veiled, opening) = (pop.veil.is_some(), pop.opening);
            // The page under it stays as drawn: only the card (and its veil) moves over it.
            let reach = if veiled {
                union(self.pane_rect(), area)
            } else {
                area
            };
            self.compose_area(reach);
            if !moving {
                self.card_pop = None;
                // Open, the editor itself is drawn into the page.
                if opening && veiled {
                    self.damage.mark(Damage::Pane);
                } else if opening {
                    self.damage_area(area);
                }
            }
        }
        if let Some(list) = &mut self.popup {
            let changed = list.step(now);
            let gone = list.is_gone();
            if changed || gone {
                self.mark_popup();
            }
            if gone {
                self.popup = None;
            }
        }
        self.step_scrollers(now);
    }

    /// The buttons' springs and the view switcher's pill: they follow the pointer, and only
    /// what moves is repainted.
    /// Aims the buttons' springs at what is under the pointer and what is held.
    fn sync_buttons(&mut self) {
        let hovered = self
            .state
            .hovered
            .filter(|&hit| animates(hit))
            .map(button_key);
        let pressed = self
            .state
            .pressed
            .filter(|&hit| animates(hit))
            .map(button_key)
            .filter(|&hit| hovered == Some(hit));
        self.buttons.set_hovered(hovered);
        self.buttons.set_pressed(pressed);
    }

    /// Marks what changes when the pointer comes onto or leaves `hit`, or presses or lets go
    /// of it. A button on springs repaints itself as they move, so it only sets them off.
    fn mark_hit(&mut self, hit: Option<Hit>) {
        let Some(hit) = hit else {
            return;
        };
        if animates(hit) {
            self.sync_buttons();
            return;
        }
        // On the open editor's card, only the card changes (a field's well, the focus).
        let on_card = match hit {
            Hit::Editor(_) => self.editor.is_some(),
            Hit::Alarm(AlarmHit::Field(_) | AlarmHit::Card) => {
                self.alarm_editor.is_some()
            }
            _ => false,
        };
        if on_card {
            self.repaint_card(self.open_card());
            return;
        }
        self.damage.mark(if in_sidebar(Some(hit)) {
            Damage::Sidebar
        } else {
            Damage::Pane
        });
    }

    /// The card open over the window, whichever it is: the event editor's, the alarm editor's or
    /// the city picker's.
    fn open_card(&self) -> Option<RectF> {
        self.layout.card()
    }

    /// Whether `(x, y)` is on the open card.
    fn on_card(&self, x: f32, y: f32) -> bool {
        self.open_card().is_some_and(|card| card.contains(x, y))
    }

    /// `draw`, a part of the window to be drawn afresh, with all of the open card when the card
    /// reaches over the sidebar and `draw` touches it. The pane and the sidebar are repainted
    /// apart, and half a card's glass cannot see what lies under the other half.
    fn with_card_over_sidebar(&self, draw: ScreenRect) -> ScreenRect {
        // On its way, or carried, it is not in the page.
        let resting = self.card_pop.is_none() && self.card_drag.is_none();
        let Some(card) = self.open_card().filter(|_| resting) else {
            return draw;
        };
        let reach = inflate(card, CARD_REACH * self.layout.scale);
        let touched = intersect(rect_f(draw), reach);
        if reach.x >= self.layout.pane.x || touched.width <= 0.0 || touched.height <= 0.0 {
            return draw;
        }
        let (w, h, _) = self.size;
        screen_rect(reach, w as i32, h as i32).map_or(draw, |reach| union_screen(draw, reach))
    }

    /// Whether `draw` is only part of the open card, with nothing moving under it: the scene
    /// copies the card's glass back there, whatever the card is over.
    fn within_card(&self, draw: ScreenRect) -> bool {
        if self.popup.is_some() || self.scrollers.picker.is_animating() {
            return false;
        }
        let still = !self.backdrop_moves() && !self.sidebar.is_moving(&self.layout);
        self.open_card().is_some_and(|card| {
            let on_card = intersect(rect_f(draw), inset_rect(card, 1.0));
            still && on_card == rect_f(draw)
        })
    }

    /// Repaints what is on the open editor's card, which was `before` the change: its pane of
    /// glass is copied back, not blurred again. A card that moved, grew or shrank repaints the
    /// pane.
    fn repaint_card(&mut self, before: Option<RectF>) {
        match (before, self.open_card()) {
            // Within its edge, so the scene sees part of the card and keeps its glass.
            (Some(was), Some(card)) if was == card => self.damage_area(inset_rect(card, 1.0)),
            (was, _) => {
                self.damage.mark(Damage::Pane);
                // What it no longer covers, over the sidebar too.
                if let Some(was) = was {
                    self.damage_area(inflate(was, CARD_REACH * self.layout.scale));
                }
            }
        }
    }

    /// Marks the switch of `control`, which is moving: only around it.
    fn mark_switch(&mut self, control: Option<Toggle>) {
        let rect = match control {
            Some(Toggle::AllDay) => self
                .layout
                .editor
                .as_ref()
                .and_then(|editor| editor.field(EditorField::AllDay)),
            Some(Toggle::Snooze) => self
                .layout
                .alarms
                .as_ref()
                .and_then(|alarms| alarms.editor.as_ref())
                .and_then(|card| card.field(AlarmField::Snooze)),
            Some(Toggle::Alarm(id)) => self.layout.rect_of(Hit::Alarm(AlarmHit::Switch(id))),
            None => None,
        };
        match rect {
            Some(rect) => self.damage_area(inflate(rect, 20.0 * self.layout.scale)),
            None => self.damage.mark(Damage::Pane),
        }
    }

    fn step_buttons(&mut self, now: Instant) {
        self.sync_buttons();
        // Each moving button repaints, the frame it comes to rest in too.
        let (mut area, mut pane) = (None::<RectF>, false);
        for hit in self.buttons.moving() {
            match self.button_area(hit) {
                Some(rect) => area = Some(area.map_or(rect, |area| union(area, rect))),
                None => pane = true,
            }
        }
        self.buttons.step(now);
        if self.section == Section::Calendar {
            let view = self.state.view;
            if let Some(&(_, rect)) = self.layout.view_segments.iter().find(|(v, _)| *v == view) {
                self.pill.aim(view, rect);
            }
            // Held, the pill turns liquid; a press on another view glides it there, liquid.
            let held = self.state.pressed == Some(Hit::View(view))
                && self.state.hovered == Some(Hit::View(view));
            self.pill.set_held(held);
        }
        if self.pill.step(now) {
            let track = inflate(self.layout.view_track, 16.0 * self.layout.scale);
            area = Some(area.map_or(track, |area| union(area, track)));
        }
        if pane {
            self.damage.mark(Damage::Pane);
        }
        if let Some(area) = area {
            self.damage_area(area);
        }
        if self.stopwatch_live() {
            self.damage.mark(Damage::Live);
        }
    }

    fn needs_frame(&self, minimized: bool) -> bool {
        !self.closing
            && !minimized
            && (self.switch.is_moving()
                || self.buttons.is_moving()
                || self.pill.is_moving()
                || self.card_pop.is_some()
                || self.selection.is_moving()
                || self.mini_selection.is_moving()
                || !self.fades.is_empty()
                || self.mini_slide.is_some()
                || self.sidebar.is_moving(&self.layout)
                || self.lights_anim.is_animating()
                || self.slide.is_some()
                || self.zoom.is_some()
                || self.popup.as_ref().is_some_and(PopupList::is_moving)
                || self.scrollers.is_animating()
                || self.stopwatch_live()
                || self.needs_paint())
    }

    fn needs_paint(&self) -> bool {
        self.present_failures < PRESENT_ATTEMPTS
            && (self.damage != Damage::Clean || self.area.is_some() || self.overlay.is_some())
    }

    /// Re-reads how bright the wallpaper is behind the sidebar.
    fn sample_wallpaper(&mut self, window: &MakoAppWindow) {
        let frame = window.window_rect();
        self.wallpaper.follow(frame, window.wake_handle());
        let column = ScreenRect::new(
            frame.x,
            frame.y,
            (self.layout.pane.x as i32).min(frame.width),
            frame.height,
        );
        let luma = self.wallpaper.luminance(column);
        if luma.is_some() && luma != self.state.backdrop_luma {
            self.state.backdrop_luma = luma;
            self.damage = Damage::Full;
        }
    }

    fn bring_forward(&mut self, window: &MakoAppWindow) {
        window.focus_and_restore();
        self.set_focused(window.is_active());
        self.present_failures = 0;
        self.damage = Damage::Full;
    }

    /// Handles one incoming IPC message. Returns `true` when the message should bring the
    /// Calendar window forward (background mutations from Spotlight/Menu Bar never steal focus).
    fn apply_ipc_message(&mut self, message: CalendarMessage) -> bool {
        match message {
            CalendarMessage::Focus => true,
            CalendarMessage::ShowDate { date } => {
                if date.is_valid() {
                    self.dismiss_editor();
                    self.show_section(Section::Calendar);
                    self.select(date);
                }
                true
            }
            CalendarMessage::ShowEvent { event, date } => {
                if date.is_valid() {
                    self.dismiss_editor();
                    self.show_section(Section::Calendar);
                    self.select(date);
                    let occurrence = self.agenda.iter().find(|item| item.event == event);
                    if let Some(start) = occurrence.map(|item| item.start) {
                        self.open_event(event, start, date);
                    }
                }
                true
            }
            CalendarMessage::ShowSection { section } => {
                self.show_section(section);
                true
            }
            CalendarMessage::AppearanceChanged { appearance } => {
                self.set_appearance(appearance);
                false
            }
            CalendarMessage::RuntimeChanged => {
                self.reload_runtime();
                false
            }
            CalendarMessage::RestartTimer { timer } => {
                self.restart_timer(timer);
                false
            }
            CalendarMessage::StartTimer { duration_ms, label } => {
                self.data
                    .start_quick_timer(duration_ms, label, (self.now_ms)());
                self.save();
                self.update_layout();
                if self.section == Section::Timer {
                    self.damage.mark(Damage::Pane);
                }
                false
            }
            CalendarMessage::PauseTimer { timer } => {
                if self.data.pause_timer(timer, (self.now_ms)()) {
                    self.save();
                    self.update_layout();
                    if self.section == Section::Timer {
                        self.damage.mark(Damage::Pane);
                    }
                }
                false
            }
            CalendarMessage::ResumeTimer { timer } => {
                if self.data.resume_timer(timer, (self.now_ms)()) {
                    self.save();
                    self.update_layout();
                    if self.section == Section::Timer {
                        self.damage.mark(Damage::Pane);
                    }
                }
                false
            }
            CalendarMessage::AddTimerTime { timer, extra_ms } => {
                if self.data.add_timer_time(timer, extra_ms, (self.now_ms)()) {
                    self.save();
                    self.update_layout();
                    if self.section == Section::Timer {
                        self.damage.mark(Damage::Pane);
                    }
                }
                false
            }
            CalendarMessage::ResetTimer { timer } => {
                if self.data.reset_timer(timer) {
                    self.save();
                    self.update_layout();
                    if self.section == Section::Timer {
                        self.damage.mark(Damage::Pane);
                    }
                }
                false
            }
            CalendarMessage::RemoveTimer { timer } => {
                if self.data.remove_timer(timer) {
                    self.save();
                    self.update_layout();
                    if self.section == Section::Timer {
                        self.damage.mark(Damage::Pane);
                    }
                }
                false
            }
            CalendarMessage::CreateAlarm { time, label } => {
                self.data.create_quick_alarm(time, label, self.now());
                self.save();
                self.update_layout();
                if self.section == Section::Alarms {
                    self.damage.mark(Damage::Pane);
                }
                false
            }
            CalendarMessage::CreateEvent {
                title,
                start,
                duration_minutes,
            } => {
                if start.date.is_valid() && !title.trim().is_empty() {
                    let lang = self.strings.lang;
                    self.data
                        .create_quick_event(title, start, duration_minutes, lang);
                    self.save();
                    self.refresh();
                    if self.section == Section::Calendar {
                        self.damage = Damage::Full;
                    }
                }
                false
            }
        }
    }

    fn handle_inbox(&mut self, window: &MakoAppWindow) {
        self.sample_wallpaper(window);
        self.refresh_today();
        // The clock thread's wake for a running timer: its next second, or its ring's step.
        if self.section == Section::Timer
            && self
                .data
                .timers
                .iter()
                .any(|timer| matches!(timer.state, TimerState::Running { .. }))
        {
            self.damage.mark(Damage::Live);
        }
        let messages: Vec<CalendarMessage> = self
            .inbox
            .as_ref()
            .map(|inbox| inbox.try_iter().collect())
            .unwrap_or_default();
        for message in messages {
            if self.apply_ipc_message(message) {
                self.bring_forward(window);
            }
        }
    }

    fn close(&mut self, window: &MakoAppWindow) {
        self.dismiss_editor();
        self.dismiss_alarm_editor();
        self.popup = None;
        self.picker = None;
        // Remembered as it was when last a plain window, not maximized or minimized.
        if !window.is_minimized() && !window.is_maximized() {
            let rect = window.window_rect();
            let place = Some((rect.x, rect.y, rect.width, rect.height));
            if self.data.settings.window != place {
                self.data.settings.window = place;
                self.save();
            }
        }
        self.closing = true;
        self.press = None;
        window.request_close();
    }

    /// The part of the window to redraw, when there is one.
    #[cfg(test)]
    fn take_damage(&mut self) -> Option<ScreenRect> {
        self.take_frame().map(|frame| frame.show)
    }

    /// What the next frame draws afresh and what it shows, when it changes anything.
    fn take_frame(&mut self) -> Option<FrameDamage> {
        let (w, h, _) = self.size;
        let (w, h) = (w as i32, h as i32);
        let pane_x = self.layout.pane.x as i32;
        let area = self.area.take().and_then(|r| screen_rect(r, w, h));
        let overlay = self.overlay.take().and_then(|r| screen_rect(r, w, h));
        let draw = match (self.take_whole_damage(w, h, pane_x), area) {
            (None, Some(area)) if self.within_card(area) => Some(area),
            (Some(a), Some(b)) => Some(self.with_card_over_sidebar(union_screen(a, b))),
            (damage, area) => damage
                .or(area)
                .map(|draw| self.with_card_over_sidebar(draw)),
        };
        let show = match (draw, overlay) {
            (Some(a), Some(b)) => union_screen(a, b),
            (draw, overlay) => draw.or(overlay)?,
        };
        Some(FrameDamage { show, draw })
    }

    /// The part of the window `damage` names, taking it.
    fn take_whole_damage(&mut self, w: i32, h: i32, pane_x: i32) -> Option<ScreenRect> {
        Some(match std::mem::take(&mut self.damage) {
            Damage::Clean => return None,
            Damage::Pane => ScreenRect::new(pane_x, 0, w - pane_x, h),
            Damage::Lights => {
                let r = self.layout.lights.group_rect;
                ScreenRect::new(
                    r.x.floor() as i32,
                    r.y.floor() as i32,
                    r.right().ceil() as i32 - r.x.floor() as i32,
                    r.bottom().ceil() as i32 - r.y.floor() as i32,
                )
            }
            Damage::Live => match self.live_rect() {
                Some(live) => outer(live),
                None => ScreenRect::new(pane_x, 0, w - pane_x, h),
            },
            Damage::Sidebar => ScreenRect::new(0, 0, (self.layout.pane.x.ceil() as i32).min(w), h),
            Damage::Full => ScreenRect::new(0, 0, w, h),
        })
    }

    /// Draws `rect` of the window into the frame, all of it afresh.
    #[cfg(test)]
    fn render(&mut self, rect: ScreenRect, backdrop: bool) {
        let frame = FrameDamage {
            show: rect,
            draw: Some(rect),
        };
        self.render_frame(frame, backdrop);
    }

    /// Draws what `damage` names afresh into the page, then lays what moves over the page on
    /// a copy of it in the frame; returns the part of the window that changed.
    fn render_frame(&mut self, damage: FrameDamage, backdrop: bool) -> ScreenRect {
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        let whole = ScreenRect::new(0, 0, w as i32, h as i32);
        self.frame.resize(w * h, 0);
        let mut draw = damage.draw;
        if self.base.len() != w * h {
            // A page never drawn is drawn whole.
            self.base.resize(w * h, 0);
            draw = Some(whole);
        }
        if self.backdrop_moves() {
            self.scene.forget_card_glass();
        }
        // A card about to grow open is drawn once as it will be, to carry it while it moves;
        // the page is drawn again without it, and it starts growing only now, from nothing,
        // so the time this took is not a jump in its growth.
        let unseen = self
            .card_pop
            .as_ref()
            .filter(|pop| pop.opening && pop.pixels.is_empty())
            .map(CardPop::screen_region);
        if let Some(rect) = draw {
            let pass = if self.card_pop.is_none() && self.card_drag.is_none() {
                Pass::PageAndEditors
            } else {
                Pass::Page
            };
            self.draw_frame(rect, backdrop, pass);
            // The page under a carried card changed: its glass is blurred from it afresh.
            if self.card_drag.is_some() {
                self.scene.forget_card_glass();
            } else {
                self.scene.let_card_page_go();
            }
        }
        if let Some(region) = unseen {
            // Drawn with the card on it to take the card, then put back as it was.
            let kept = rows_of(&self.base, w, region);
            self.draw_frame(region, backdrop, Pass::PageAndEditors);
            if let Some(pop) = &mut self.card_pop {
                pop.capture(&self.base, w);
                (pop.progress, pop.velocity, pop.last) = (0.0, 0.0, None);
            }
            put_rows(&mut self.base, w, region, &kept);
            draw = Some(draw.map_or(region, |draw| union_screen(draw, region)));
        }
        let show = draw.map_or(damage.show, |draw| union_screen(draw, damage.show));
        let x0 = show.x.clamp(0, w as i32) as usize;
        let y0 = show.y.clamp(0, h as i32) as usize;
        let x1 = (show.x + show.width).clamp(x0 as i32, w as i32) as usize;
        let y1 = (show.y + show.height).clamp(y0 as i32, h as i32) as usize;
        for row in (y0..y1).map(|y| y * w) {
            self.frame[row + x0..row + x1].copy_from_slice(&self.base[row + x0..row + x1]);
        }
        let show = ScreenRect::new(x0 as i32, y0 as i32, (x1 - x0) as i32, (y1 - y0) as i32);
        if let Some(zoom) = &self.zoom {
            zoom.composite(&mut self.frame, w, show);
        }
        for fade in &self.fades {
            fade.composite(&mut self.frame, w, show);
        }
        if let Some(card) = &self.card_pop {
            card.composite(&mut self.frame, w, h, show, self.layout.pane);
        }
        if self.card_drag.is_some() {
            // Its glass is drawn from the page as it is under it now.
            self.draw_frame(show, backdrop, Pass::CarriedCard);
        }
        show
    }

    /// Draws `rect` of the window as `pass` says: the page into `base`, with or without the
    /// editors' cards, or the carried card over the frame.
    fn draw_frame(&mut self, rect: ScreenRect, backdrop: bool, pass: Pass) {
        let editors = pass != Pass::Page;
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        let width = self.layout.grid.width;
        let now_ms = (self.now_ms)();
        let slide = self.slide.as_ref().map(|slide| Slide {
            layout: &slide.layout,
            page: &slide.page,
            leaving_dx: (-slide.direction * slide.progress * width).round(),
            arriving_dx: (slide.direction * (1.0 - slide.progress) * width).round(),
        });
        let view = View {
            state: &self.state,
            data: &self.data,
            strings: self.strings,
            ui: self.ui,
            period: self.period,
            page: &self.page,
            marks: &self.marks,
            editor: self
                .editor
                .as_ref()
                .filter(|_| editors)
                .map(|open| &open.editor),
            slide,
            runtime: &self.runtime,
            alarm_editor: self.alarm_editor.as_ref().filter(|_| editors),
            buttons: &self.buttons,
            pill: self.pill.motion(),
            // At rest the marks are drawn on their days, as ever.
            selection: self
                .selection
                .is_moving()
                .then(|| self.selection.drawn())
                .flatten(),
            mini_selection: self
                .mini_selection
                .is_moving()
                .then(|| self.mini_selection.drawn())
                .flatten(),
            mini_slide: self.mini_slide.as_ref().map(|slide| {
                let days = &self.layout.mini.days;
                let width = days[6].1.right() - days[0].1.x;
                MiniSlide {
                    mini: &slide.mini,
                    marks: &slide.marks,
                    leaving_dx: (-slide.direction * slide.progress * width).round(),
                    arriving_dx: (slide.direction * (1.0 - slide.progress) * width).round(),
                }
            }),
            clocks: ClockView {
                now_ms,
                composer: Some(&self.composer),
                world: Some(WorldNow {
                    utc_ms: now_ms,
                    zones: self.zones,
                }),
                picker: self.picker.as_ref().filter(|_| editors),
            },
            // A card on its way brings its own veil.
            veil: (self.alarm_editor.is_some() || self.picker.is_some())
                && (self.card_pop.is_none() || pass == Pass::PageAndEditors),
            popup: self.popup.as_ref().filter(|_| editors),
            scroll: self.scrollers.view(),
        };
        if pass == Pass::CarriedCard {
            // The page under it stays put while it is carried: blurred once, not at each step.
            self.scene
                .hold_card_page(&self.base, (w, h), &self.layout, &view);
            let mut frame = Canvas::new(&mut self.frame, w, h);
            self.scene
                .draw_card_over(&mut frame, &self.layout, &view, rect);
            return;
        }
        self.scene.draw(
            &mut Canvas::new(&mut self.base, w, h),
            &self.layout,
            &view,
            backdrop,
            rect,
        );
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        let size = window.client_size_and_dpi();
        if self.size != size {
            self.resize(size);
        }
        if self.closing || window.is_minimized() {
            return;
        }
        self.step_motion(Instant::now());
        let dark = self.state.dark();
        window.set_glass(self.state.appearance.glass, dark);
        let Some(damage) = self.take_frame() else {
            return;
        };
        if self.host_dark != dark {
            window.set_dark_mode(dark);
            self.host_dark = dark;
        }
        let rect = self.render_frame(damage, window.has_glass_backdrop());
        let (w, h, _) = self.size;
        window.set_glass_width(self.layout.pane.x);
        match window.present_rects(w, h, &self.frame, &[rect]) {
            Ok(()) => self.present_failures = 0,
            Err(err) => {
                self.damage = Damage::Full;
                self.present_failures += 1;
                if self.present_failures == PRESENT_ATTEMPTS {
                    eprintln!("presenting Mako Calendar: {err}");
                    if window.has_glass_backdrop() {
                        window.request_close();
                    }
                }
            }
        }
    }

    fn apply_ask(&mut self, window: &mut MakoAppWindow, ask: PointerAsk) {
        if ask.capture {
            window.capture_pointer();
        }
        if ask.release {
            window.release_pointer();
        }
        match ask.chrome {
            Some(ChromeAction::Close) => self.close(window),
            Some(ChromeAction::Minimize) => window.minimize(),
            Some(ChromeAction::ToggleMaximize) => {
                window.toggle_maximize();
                self.damage = Damage::Full;
            }
            _ => {}
        }
    }
}

impl AppWindowHandler for CalendarApp {
    fn menus(&mut self) -> Vec<AppMenu> {
        self.app_menus()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        if let Some(action) = self.menu_actions.get(command) {
            self.run_menu_action(action);
        }
        self.update_watch(window.is_minimized());
        window.set_animating(self.needs_frame(window.is_minimized()));
    }

    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        let light = if self.on_card(x, y) {
            None
        } else {
            let lights = &self.layout.lights;
            [
                (lights.close, TrafficLightKind::Close),
                (lights.minimize, TrafficLightKind::Minimize),
                (lights.maximize, TrafficLightKind::Maximize),
            ]
            .into_iter()
            .find_map(|(rect, button)| rect.contains(x, y).then_some(button))
        };
        standard_chrome_hit_test(
            self.size.0 as f32,
            self.size.1 as f32,
            self.layout.scale,
            true,
            self.maximized,
            x,
            y,
            light,
            self.layout.is_drag_area(x, y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        let over_text = |field: EditorField| {
            self.editor
                .as_ref()
                .is_some_and(|open| open.editor.text_field(field).is_some())
        };
        match (self.press, self.state.hovered) {
            (
                Some(
                    Press::Text(_)
                    | Press::AlarmText(_)
                    | Press::ComposerText(_)
                    | Press::SearchText,
                ),
                _,
            ) => WinCursor::Text,
            (Some(Press::Block { resize: true, .. }), _) => WinCursor::ResizeNs,
            (Some(_), _) => WinCursor::Arrow,
            (_, Some(Hit::Editor(EditorHit::Field(field)))) if over_text(field) => WinCursor::Text,
            (_, Some(Hit::Alarm(AlarmHit::Field(AlarmField::Time | AlarmField::Label)))) => {
                WinCursor::Text
            }
            (
                _,
                Some(
                    Hit::Timer(TimerHit::Composer(ComposerField::Duration | ComposerField::Label))
                    | Hit::World(WorldHit::Search),
                ),
            ) => WinCursor::Text,
            (_, Some(Hit::BlockEnd { .. })) => WinCursor::ResizeNs,
            _ => WinCursor::Arrow,
        }
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::MouseMove { x, y, mods } => self.pointer_moved(x, y, mods),
            AppWindowEvent::MouseLeave => self.pointer_left(),
            AppWindowEvent::MouseDown {
                x,
                y,
                button: 0,
                mods,
            } => {
                let ask = self.pressed(x, y, mods, false);
                self.apply_ask(window, ask);
            }
            AppWindowEvent::DoubleClick { x, y, mods } => {
                let ask = self.pressed(x, y, mods, true);
                self.apply_ask(window, ask);
            }
            // The mouse's side buttons turn the calendar's page, as in a browser.
            AppWindowEvent::MouseDown { button: 3, .. }
                if !self.popup_is_open()
                    && self.editor.is_none()
                    && self.section == Section::Calendar =>
            {
                self.turn(-1);
            }
            AppWindowEvent::MouseDown { button: 4, .. }
                if !self.popup_is_open()
                    && self.editor.is_none()
                    && self.section == Section::Calendar =>
            {
                self.turn(1);
            }
            AppWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                let ask = self.released(x, y);
                self.apply_ask(window, ask);
            }
            AppWindowEvent::CaptureLost => self.press_cancelled(),
            AppWindowEvent::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                mods,
            } => {
                if delta_x != 0.0 {
                    self.wheel(x, y, delta_x, true);
                } else if mods.shift {
                    self.wheel(x, y, -delta_y, true);
                } else {
                    self.wheel(x, y, delta_y, false);
                }
            }
            AppWindowEvent::KeyDown { vk, mods } => self.key(vk, mods),
            AppWindowEvent::Char(ch) => self.typed(ch),
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.state.os_dark = dark;
                self.damage = Damage::Full;
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.system_reduce_motion = reduced;
                self.sync_reduced_motion();
            }
            AppWindowEvent::MoveFinished => self.sample_wallpaper(window),
            AppWindowEvent::WallpaperChanged => {
                self.wallpaper
                    .load(window.window_rect(), window.wake_handle());
            }
            AppWindowEvent::FocusChanged(focused) => {
                if focused {
                    self.refresh_today();
                } else {
                    self.popup = None;
                    window.release_pointer();
                    self.press_cancelled();
                }
                self.set_focused(focused);
                // Focus rings and the caret show only in the active window.
                if self.state.keyboard_focus.is_some()
                    || self.editor.is_some()
                    || self.alarm_editor.is_some()
                    || self.picker.is_some()
                {
                    self.damage = Damage::Full;
                }
            }
            AppWindowEvent::Minimized => {
                // Release both CPU framebuffers while minimized; reallocated cleanly on restore.
                self.frame = Vec::new();
                self.base = Vec::new();
                self.damage = Damage::Full;
            }
            AppWindowEvent::PaintRequested => {
                self.refresh_today();
                self.damage = Damage::Full;
            }
            AppWindowEvent::Resized { maximized, .. } => {
                self.maximized = maximized;
                if !window.has_glass_backdrop() {
                    self.present_failures = 0;
                }
                self.damage = Damage::Full;
            }
            AppWindowEvent::AnimationTick => self.paint(window),
            AppWindowEvent::WorkerWake => self.handle_inbox(window),
            AppWindowEvent::CloseRequested => self.close(window),
            _ => {}
        }
        self.update_watch(window.is_minimized());
        window.set_animating(self.needs_frame(window.is_minimized()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::cities::find_city;
    use shell_core::calendar::{
        Alarm, Event, Repeat, RepeatUnit, Stopwatch, StopwatchState, Timer, WeekdaySet, occurrences,
    };
    use std::cell::Cell;

    const TODAY: Date = Date::new(2026, 12, 7);
    const NO_MODS: WinModifiers = WinModifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const CTRL: WinModifiers = WinModifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };

    /// Half past ten on the morning of `TODAY`.
    fn fixed_clock() -> (Date, TimeOfDay) {
        (TODAY, TimeOfDay::new(10, 30))
    }

    /// The window blurs what is behind the sidebar only (`set_glass_width`).
    #[test]
    fn nothing_but_the_sidebar_is_see_through() {
        use CalendarView::{Day, Month, Week, Year};
        for view in [Day, Week, Month, Year] {
            let mut app = app_with(&[]);
            app.show_view(view);
            run_frames(&mut app, Instant::now());
            let (w, h, _) = app.size;
            app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
            let pane = app.layout.pane.x.ceil() as usize;
            let opaque = |row: &[u32]| row[pane..].iter().all(|px| px >> 24 == 0xFF);
            assert!(app.frame.chunks_exact(w as usize).all(opaque), "{view:?}");
            assert!(app.frame[..pane].iter().any(|px| px >> 24 < 0xFF));
        }
    }

    fn app_with(events: &[(&str, Date, u8)]) -> CalendarApp {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[
            ("Pessoal", 0xFF_0A84FF),
            ("Trabalho", 0xFF_AF52DE),
            ("Família", 0xFF_34C759),
        ]);
        for &(title, day, hour) in events {
            let id = data.new_id();
            data.events.push(Event {
                id,
                calendar: data.calendars[0].id,
                title: title.into(),
                start: day.at(hour, 0),
                end: day.at(hour + 1, 0),
                ..Event::default()
            });
        }
        CalendarApp::new(
            data,
            None,
            Appearance::default(),
            false,
            (Language::PtBr, true),
            (1040, 700, 1.0),
            fixed_clock,
            &Win32FontSource.load_ui_fonts(),
        )
    }

    fn center(rect: shell_ui::RectF) -> (f32, f32) {
        (rect.center_x(), rect.center_y())
    }

    fn click(app: &mut CalendarApp, (x, y): (f32, f32)) {
        app.pointer_moved(x, y, NO_MODS);
        app.pressed(x, y, NO_MODS, false);
        app.released(x, y);
    }

    /// Presses at `from`, moves through the middle to `to` and lets go there.
    fn drag(app: &mut CalendarApp, from: (f32, f32), to: (f32, f32)) {
        app.pointer_moved(from.0, from.1, NO_MODS);
        app.pressed(from.0, from.1, NO_MODS, false);
        app.pointer_moved((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5, NO_MODS);
        app.pointer_moved(to.0, to.1, NO_MODS);
        app.released(to.0, to.1);
    }

    fn type_text(app: &mut CalendarApp, text: &str) {
        for ch in text.chars() {
            app.typed(ch);
        }
    }

    /// Runs the springs until nothing asks for a frame; returns how many frames it took.
    fn settle(app: &mut CalendarApp) -> usize {
        let start = Instant::now();
        let mut frames = 0;
        while app.needs_frame(false) && frames < 600 {
            frames += 1;
            app.step_motion(start + Duration::from_millis(8 * frames as u64));
            app.take_damage();
        }
        frames
    }

    #[test]
    fn a_window_closed_on_a_monitor_that_is_gone_opens_on_the_primary() {
        let primary = MonitorMetrics {
            screen_rect: ScreenRect::new(0, 0, 1920, 1080),
            work_area: ScreenRect::new(0, 0, 1920, 1040),
            dpi_scale: 1.0,
        };
        let areas = [primary.work_area];
        let centred = ScreenRect::new(440, 170, 1040, 700);
        assert_eq!(opening_rect(None, &areas, primary), centred);
        let kept = (200, 120, 1200, 760);
        assert_eq!(
            opening_rect(Some(kept), &areas, primary),
            ScreenRect::new(200, 120, 1200, 760)
        );
        // Left on a second monitor that is no longer there, or dragged off the top.
        assert_eq!(
            opening_rect(Some((2400, 100, 1200, 760)), &areas, primary),
            centred
        );
        assert_eq!(
            opening_rect(Some((200, -400, 1200, 760)), &areas, primary),
            centred
        );
        // A scaled display gets the same size in DIPs, and never more than its work area.
        let scaled = MonitorMetrics {
            dpi_scale: 1.5,
            ..primary
        };
        let rect = opening_rect(None, &areas, scaled);
        assert_eq!((rect.width, rect.height), (1560, 1020));
    }

    #[test]
    fn clicking_a_day_selects_it_and_a_double_click_makes_an_event_there() {
        let mut app = app_with(&[]);
        let day = Date::new(2026, 12, 16);
        let cell = center(app.layout.cell(day).unwrap());
        click(&mut app, cell);
        assert_eq!(app.state.selected, day);
        assert!(app.editor.is_none());
        // The second press of a double click opens the editor on that day.
        app.pressed(cell.0, cell.1, NO_MODS, true);
        app.released(cell.0, cell.1);
        let open = app.editor.as_ref().expect("the editor is open");
        assert_eq!((open.anchor, open.editor.start), (day, day.at(9, 0)));
        assert!(app.layout.editor.is_some());

        type_text(&mut app, "Reunião");
        app.key(vk::ENTER, NO_MODS);
        assert!(app.editor.is_none() && app.layout.editor.is_none());
        let event = app.data.events.last().unwrap();
        assert_eq!(
            (event.title.as_str(), event.start),
            ("Reunião", day.at(9, 0))
        );
        // It shows on the page and in the day's agenda.
        assert_eq!(app.layout.chips.len(), 1);
        assert_eq!(app.agenda.len(), 1);
    }

    #[test]
    fn a_click_outside_the_editor_keeps_what_was_typed_and_drops_an_untouched_new_event() {
        let mut app = app_with(&[]);
        app.key(KEY_N, CTRL);
        assert!(app.editor.is_some());
        let outside = center(app.layout.today);
        click(&mut app, outside);
        assert!(app.editor.is_none());
        assert!(
            app.data.events.is_empty(),
            "nothing was typed: no event is made"
        );
        // The click only put the editor away: Today was not pressed through it.
        app.key(KEY_N, CTRL);
        type_text(&mut app, "Almoço");
        click(&mut app, outside);
        assert!(app.editor.is_none());
        assert_eq!(app.data.events.len(), 1);
        assert_eq!(app.data.events[0].title, "Almoço");
        // Escape drops the edit.
        app.key(KEY_N, CTRL);
        type_text(&mut app, "Outro");
        app.key(vk::ESCAPE, NO_MODS);
        assert_eq!(app.data.events.len(), 1);
    }

    #[test]
    fn an_event_opens_on_a_click_and_moves_when_dragged_to_another_day() {
        let mut app = app_with(&[("Dentista", TODAY, 15)]);
        let id = app.data.events[0].id;
        let chip = center(app.layout.chips[0].rect);
        click(&mut app, chip);
        let open = app.editor.as_ref().expect("a click opens the event");
        assert_eq!(open.editor.id, Some(id));
        assert_eq!(open.editor.title.text(), "Dentista");
        app.key(vk::ESCAPE, NO_MODS);

        let target = Date::new(2026, 12, 10);
        let to = center(app.layout.cell(target).unwrap());
        let chip = center(app.layout.chips[0].rect);
        app.pointer_moved(chip.0, chip.1, NO_MODS);
        assert!(app.pressed(chip.0, chip.1, NO_MODS, false).capture);
        // A twitch of the hand is not a drag.
        app.pointer_moved(chip.0 + 2.0, chip.1 + 1.0, NO_MODS);
        assert!(app.state.drag.is_none());
        app.pointer_moved(to.0, to.1, NO_MODS);
        assert_eq!(app.state.drag.map(|drag| drag.target), Some(Some(target)));
        assert!(app.released(to.0, to.1).release);
        assert!(app.state.drag.is_none() && app.editor.is_none());
        let event = &app.data.events[0];
        assert_eq!(
            (event.start, event.end),
            (target.at(15, 0), target.at(16, 0))
        );
        assert_eq!(app.state.selected, target);
    }

    #[test]
    fn dragging_a_repeating_event_moves_the_whole_series() {
        let mut app = app_with(&[("Aula", TODAY, 8)]);
        app.data.events[0].repeat = Repeat::every(RepeatUnit::Week);
        app.data.events[0].skipped = vec![Date::new(2026, 12, 21)];
        app.refresh();
        // Dragged from its second occurrence (the 14th) to the next day.
        let from = Date::new(2026, 12, 14);
        let chip = app
            .layout
            .chips
            .iter()
            .find(|chip| chip.first_day == from)
            .map(|chip| center(chip.rect))
            .unwrap();
        let to = center(app.layout.cell(from.add_days(1)).unwrap());
        app.pressed(chip.0, chip.1, NO_MODS, false);
        app.pointer_moved(to.0, to.1, NO_MODS);
        app.released(to.0, to.1);
        let event = &app.data.events[0];
        assert_eq!(event.start, TODAY.add_days(1).at(8, 0));
        assert_eq!(event.skipped, vec![Date::new(2026, 12, 22)]);
        let days: Vec<Date> = occurrences(event, TODAY.midnight(), TODAY.add_days(20).midnight())
            .iter()
            .map(|occurrence| occurrence.start.date)
            .collect();
        assert_eq!(days, vec![Date::new(2026, 12, 8), Date::new(2026, 12, 15)]);
    }

    #[test]
    fn turning_the_month_slides_the_page_and_settles_to_no_frames() {
        let mut app = app_with(&[]);
        app.take_damage();
        settle(&mut app);
        assert!(!app.needs_frame(false), "idle: nothing asks for a frame");

        let forward = center(app.layout.nav_forward);
        click(&mut app, forward);
        assert_eq!(app.period, Date::new(2027, 1, 1));
        assert_eq!(app.page.month, app.period);
        assert_eq!(
            app.state.selected, TODAY,
            "turning the page keeps the selected day"
        );
        let slide = app.slide.as_ref().expect("the old page slides out");
        assert_eq!(
            (slide.page.month, slide.direction),
            (Date::new(2026, 12, 1), 1.0)
        );
        let frames = settle(&mut app);
        assert!(app.slide.is_none(), "the slide ends within {frames} frames");
        assert!(
            (20..200).contains(&frames),
            "a short slide, not a jump: {frames}"
        );
        assert!(!app.needs_frame(false));

        // The keyboard, the wheel and Today turn it too.
        app.key(vk::PAGE_UP, NO_MODS);
        assert_eq!(app.period, Date::new(2026, 12, 1));
        assert_eq!(app.slide.as_ref().map(|slide| slide.direction), Some(-1.0));
        let grid = center(app.layout.grid);
        app.wheel(grid.0, grid.1, -1.0, false);
        assert_eq!(app.period, Date::new(2027, 1, 1));
        app.key(KEY_T, NO_MODS);
        assert_eq!(
            (app.period, app.state.selected),
            (Date::new(2026, 12, 1), TODAY)
        );
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn arrows_move_the_selected_day_across_months_and_enter_opens_its_event() {
        let mut app = app_with(&[("Voo", Date::new(2027, 1, 2), 6)]);
        app.key(vk::RIGHT, NO_MODS);
        assert_eq!(app.state.selected, Date::new(2026, 12, 8));
        for _ in 0..3 {
            app.key(vk::DOWN, NO_MODS);
        }
        assert_eq!(app.state.selected, Date::new(2026, 12, 29));
        app.key(vk::DOWN, NO_MODS);
        // Into January: the page follows the day.
        assert_eq!(app.state.selected, Date::new(2027, 1, 5));
        assert_eq!(app.period, Date::new(2027, 1, 1));
        for _ in 0..3 {
            app.key(vk::LEFT, NO_MODS);
        }
        assert_eq!(app.agenda.len(), 1);
        app.key(vk::ENTER, NO_MODS);
        let open = app.editor.as_ref().expect("Enter opens the day's event");
        assert_eq!(open.editor.title.text(), "Voo");
        // With the editor open, arrows belong to it.
        app.key(vk::DOWN, NO_MODS);
        assert_eq!(app.state.selected, Date::new(2027, 1, 2));
    }

    #[test]
    fn tab_walks_the_controls_and_enter_presses_the_focused_one() {
        let mut app = app_with(&[("Dentista", TODAY, 15)]);
        app.key(vk::TAB, NO_MODS);
        assert_eq!(app.state.keyboard_focus, Some(Hit::Add));
        app.key(vk::TAB, NO_MODS);
        // The views, finest first.
        assert_eq!(app.state.keyboard_focus, Some(Hit::View(CalendarView::Day)));
        // On to the calendars: Space hides the first, and its event leaves the page.
        for _ in 0..7 {
            app.key(vk::TAB, NO_MODS);
        }
        let first = app.data.calendars[0].id;
        assert_eq!(app.state.keyboard_focus, Some(Hit::CalendarToggle(first)));
        app.key(vk::SPACE, NO_MODS);
        assert!(!app.data.calendars[0].visible);
        assert!(app.layout.chips.is_empty() && app.agenda.is_empty());
        app.key(vk::SPACE, NO_MODS);
        assert_eq!(app.layout.chips.len(), 1);
        // Shift+Tab from the first stop wraps to the last: the agenda's row.
        app.key(vk::ESCAPE, NO_MODS);
        assert_eq!(app.state.keyboard_focus, None);
        app.key(
            vk::TAB,
            WinModifiers {
                shift: true,
                ..NO_MODS
            },
        );
        let id = app.data.events[0].id;
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::Agenda {
                event: id,
                start: TODAY.at(15, 0),
            })
        );
        app.key(vk::DELETE, NO_MODS);
        assert!(app.data.events.is_empty());
        assert_eq!(app.state.keyboard_focus, None);
    }

    #[test]
    fn the_editor_takes_clicks_on_its_fields_and_its_switch_settles() {
        let mut app = app_with(&[]);
        app.key(KEY_N, CTRL);
        // Made today, a new event starts on the next full hour.
        assert_eq!(app.editor.as_ref().unwrap().editor.start, TODAY.at(11, 0));
        type_text(&mut app, "Viagem");
        let card = app.layout.editor.clone().unwrap();
        // A click on the switch flips "all day"; the times leave the card.
        let switch = center(card.field(EditorField::AllDay).unwrap());
        app.pointer_moved(switch.0, switch.1, NO_MODS);
        assert!(app.pressed(switch.0, switch.1, NO_MODS, false).capture);
        assert!(app.released(switch.0, switch.1).release);
        assert!(app.editor.as_ref().unwrap().editor.all_day);
        assert!(
            app.layout
                .editor
                .as_ref()
                .unwrap()
                .field(EditorField::StartTime)
                .is_none()
        );
        assert!(app.needs_frame(false), "the knob slides over");
        settle(&mut app);
        assert!(!app.needs_frame(false), "and stops");

        // The Repeat chooser opens a pop-up list; select Day, then go back to Never.
        let card = app.layout.editor.clone().unwrap();
        let repeat = card.field(EditorField::Repeat).unwrap();
        click(&mut app, center(repeat));
        assert!(app.popup_is_open());
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::ENTER, NO_MODS);
        assert!(!app.popup_is_open());
        assert_eq!(app.editor.as_ref().unwrap().editor.repeat, RepeatUnit::Day);
        app.key(vk::SPACE, NO_MODS);
        assert!(app.popup_is_open());
        app.key(vk::HOME, NO_MODS);
        app.key(vk::ENTER, NO_MODS);
        assert_eq!(
            app.editor.as_ref().unwrap().editor.repeat,
            RepeatUnit::Never
        );
        // The wheel over a date steps it by a day.
        let date = center(card.field(EditorField::EndDate).unwrap());
        app.wheel(date.0, date.1, 1.0, false);
        let editor = &app.editor.as_ref().unwrap().editor;
        assert_eq!(editor.end.date, editor.start.date.add_days(1));

        // A click in the title puts the caret there; Save writes a two-day event.
        let title = card.field(EditorField::Title).unwrap();
        click(&mut app, (title.right() - 8.0, title.center_y()));
        assert_eq!(
            app.editor.as_ref().unwrap().editor.focus,
            EditorField::Title
        );
        type_text(&mut app, "!");
        let save = center(card.field(EditorField::Save).unwrap());
        click(&mut app, save);
        assert!(app.editor.is_none());
        let event = &app.data.events[0];
        assert_eq!(event.title, "Viagem!");
        assert!(event.all_day);
        assert_eq!(event.start.minutes_until(event.end), 2 * 24 * 60);
    }

    #[test]
    fn deleting_one_day_of_a_repeating_event_asks_which_and_keeps_the_rest() {
        let mut app = app_with(&[("Aula", TODAY, 8)]);
        app.data.events[0].repeat = Repeat::every(RepeatUnit::Day);
        app.refresh();
        let id = app.data.events[0].id;
        app.open_event(id, TODAY.at(8, 0), TODAY);
        let card = app.layout.editor.clone().unwrap();
        click(&mut app, center(card.field(EditorField::Delete).unwrap()));
        let card = app
            .layout
            .editor
            .clone()
            .expect("the question is asked on the card");
        assert!(card.prompt.is_some());
        click(
            &mut app,
            center(card.field(EditorField::DeleteThis).unwrap()),
        );
        assert!(app.editor.is_none());
        assert_eq!(app.data.events[0].skipped, vec![TODAY]);
        assert!(app.agenda.is_empty(), "today's lesson is gone");
        app.select(TODAY.add_days(1));
        assert_eq!(app.agenda.len(), 1, "tomorrow's is still there");
    }

    #[test]
    fn the_small_month_turns_on_its_own_and_picks_days() {
        let mut app = app_with(&[]);
        let next = center(app.layout.mini.next);
        click(&mut app, next);
        assert_eq!(app.mini, Date::new(2027, 1, 1));
        assert_eq!(app.period, Date::new(2026, 12, 1), "the page stays put");
        let (day, rect) = app.layout.mini.days[10];
        click(&mut app, center(rect));
        assert_eq!(app.state.selected, day);
        assert_eq!(
            (app.period, app.mini),
            (day.first_of_month(), day.first_of_month())
        );
    }

    #[test]
    fn hover_marks_only_the_side_it_is_on_and_leaves_nothing_to_draw_at_rest() {
        let mut app = app_with(&[]);
        app.take_damage();
        // A calendar's row eases its light in on springs, repainting only around itself.
        let row = center(app.layout.calendar_rows[0].rect);
        app.pointer_moved(row.0, row.1, NO_MODS);
        assert_eq!(app.damage, Damage::Clean);
        assert!(app.needs_frame(false));
        app.step_motion(Instant::now());
        let area = app.take_damage().unwrap();
        assert!(
            (area.x as f32) < app.layout.pane.x && area.width < app.size.0 as i32 / 3,
            "only around the row, in the sidebar: {area:?}"
        );
        settle(&mut app);
        let cell = center(app.layout.cell(TODAY).unwrap());
        app.pointer_moved(cell.0, cell.1, NO_MODS);
        assert_eq!(
            app.damage,
            Damage::Pane,
            "left the sidebar (its row fades on springs), entered the page"
        );
        app.take_damage();
        app.pointer_moved(cell.0 + 1.0, cell.1, NO_MODS);
        assert_eq!(app.damage, Damage::Clean, "same day: nothing to redraw");
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn ctrl_numbers_change_the_view_with_a_zoom_that_settles_to_no_frames() {
        let mut app = app_with(&[("Dentista", TODAY, 15)]);
        app.render(ScreenRect::new(0, 0, 1040, 700), false);
        app.key(KEY_1 + 1, CTRL);
        assert_eq!(app.state.view, CalendarView::Week);
        assert_eq!(app.period, Date::new(2026, 12, 6));
        assert!(app.zoom.is_some(), "the month zooms into the week");
        assert!(!app.layout.has_agenda, "the week takes the agenda's room");
        let timeline = app.layout.timeline.as_ref().expect("the hours");
        assert_eq!(timeline.columns[1].0, TODAY);
        let frames = settle(&mut app);
        assert!(app.zoom.is_none(), "the zoom ends within {frames} frames");
        assert!((10..300).contains(&frames), "a zoom, not a jump: {frames}");
        assert!(!app.needs_frame(false));
        // On to the day and the year, and back to the month; the view is kept for next time.
        app.key(KEY_1, CTRL);
        assert_eq!((app.state.view, app.period), (CalendarView::Day, TODAY));
        assert!(app.layout.has_agenda);
        app.key(KEY_1 + 3, CTRL);
        assert_eq!(
            (app.state.view, app.period),
            (CalendarView::Year, Date::new(2026, 1, 1))
        );
        assert_eq!(app.data.settings.view, CalendarView::Year);
        assert!(app.layout.year.is_some() && app.layout.timeline.is_none());
        app.key(KEY_1 + 2, CTRL);
        assert_eq!(
            (app.state.view, app.period, app.state.selected),
            (CalendarView::Month, Date::new(2026, 12, 1), TODAY)
        );
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn the_week_turns_by_seven_days_and_takes_the_selected_day_along() {
        let mut app = app_with(&[]);
        app.key(KEY_1 + 1, CTRL);
        settle(&mut app);
        let at = center(app.layout.nav_forward);
        click(&mut app, at);
        assert_eq!(
            (app.state.selected, app.period),
            (TODAY.add_days(7), Date::new(2026, 12, 13))
        );
        assert_eq!(app.slide.as_ref().map(|slide| slide.direction), Some(1.0));
        settle(&mut app);
        // The arrows move the day; past the week's end the page follows.
        for _ in 0..6 {
            app.key(vk::RIGHT, NO_MODS);
        }
        assert_eq!(
            (app.state.selected, app.period),
            (Date::new(2026, 12, 20), Date::new(2026, 12, 20))
        );
        // A sideways wheel turns the week back; Up and Down scroll the hours.
        let hours = center(app.layout.timeline.as_ref().unwrap().view);
        app.wheel(hours.0, hours.1, -1.0, true);
        assert_eq!(app.period, Date::new(2026, 12, 13));
        let before = app.scrollers.hours.target();
        app.key(vk::DOWN, NO_MODS);
        assert_eq!(app.scrollers.hours.target(), before + timeline::HOUR_H);
        assert!(app.scrollers.hours.is_animating());
        settle(&mut app);
        assert_eq!(app.scrollers.hours.offset(), before + timeline::HOUR_H);
        // T comes back to today, its hours a little before now.
        app.key(KEY_T, NO_MODS);
        assert_eq!(
            (app.period, app.state.selected),
            (Date::new(2026, 12, 6), TODAY)
        );
        assert_eq!(app.scrollers.hours.offset(), scroll_to_minute(9 * 60));
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn dragging_a_block_moves_it_by_quarter_hours_and_its_lower_edge_moves_its_end() {
        let mut app = app_with(&[("Dentista", TODAY, 15)]);
        app.key(KEY_1 + 1, CTRL);
        settle(&mut app);
        app.jump_scroll(ScrollKind::Hours, scroll_to_minute(12 * 60));
        app.update_layout();
        let id = app.data.events[0].id;
        let hour = timeline::HOUR_H;
        let timeline = app.layout.timeline.as_ref().unwrap();
        let block = timeline.block(id, TODAY.at(15, 0)).unwrap();
        let tuesday = timeline.column(TODAY.add_days(1)).unwrap();
        // An hour and a bit later, on the next day: it lands on the quarter hour.
        let from = (block.center_x(), block.y + 10.0);
        drag(&mut app, from, (tuesday.center_x(), from.1 + hour + 5.0));
        let tue = TODAY.add_days(1);
        let event = app.data.event(id).unwrap();
        assert_eq!((event.start, event.end), (tue.at(16, 0), tue.at(17, 0)));
        assert_eq!(app.state.selected, tue);
        assert!(app.state.time_drag.is_none() && app.press.is_none());

        // Its lower edge, pulled half an hour down, makes it end later.
        let block = app
            .layout
            .timeline
            .as_ref()
            .unwrap()
            .block(id, tue.at(16, 0))
            .unwrap();
        let edge = (block.center_x(), block.bottom() - 2.0);
        assert!(matches!(
            app.layout.hit(edge.0, edge.1),
            Some(Hit::BlockEnd { .. })
        ));
        drag(&mut app, edge, (edge.0, edge.1 + hour * 0.5));
        let event = app.data.event(id).unwrap();
        assert_eq!((event.start, event.end), (tue.at(16, 0), tue.at(17, 30)));
        // Pulled above its start, it keeps a quarter of an hour.
        let block = app
            .layout
            .timeline
            .as_ref()
            .unwrap()
            .block(id, tue.at(16, 0))
            .unwrap();
        let edge = (block.center_x(), block.bottom() - 2.0);
        drag(&mut app, edge, (edge.0, block.y - 3.0 * hour));
        let event = app.data.event(id).unwrap();
        assert_eq!((event.start, event.end), (tue.at(16, 0), tue.at(16, 15)));
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn a_double_click_on_an_empty_half_hour_makes_an_event_there_and_only_there() {
        let mut app = app_with(&[]);
        app.key(KEY_1, CTRL);
        settle(&mut app);
        let at = center(app.layout.today);
        click(&mut app, at);
        let timeline = app.layout.timeline.as_ref().unwrap();
        let column = timeline.columns[0].1;
        let slot = (column.center_x(), timeline.y_of(11.0 * 60.0 + 40.0));
        assert_eq!(
            app.layout.hit(slot.0, slot.1),
            Some(Hit::Slot(TODAY.at(11, 30)))
        );
        // The first press after a click on Today is not the second of a double click.
        app.pressed(slot.0, slot.1, NO_MODS, true);
        app.released(slot.0, slot.1);
        assert!(app.editor.is_none());
        app.pressed(slot.0, slot.1, NO_MODS, true);
        app.released(slot.0, slot.1);
        let open = app
            .editor
            .as_ref()
            .expect("the double click makes an event");
        assert_eq!(
            (open.editor.id, open.editor.start, open.editor.all_day),
            (None, TODAY.at(11, 30), false)
        );
        // In the strip above the hours, it makes one that lasts all day.
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.editor.is_none());
        let strip = center(app.layout.timeline.as_ref().unwrap().strip_cells[0].1);
        app.pressed(strip.0, strip.1, NO_MODS, false);
        app.released(strip.0, strip.1);
        app.pressed(strip.0, strip.1, NO_MODS, true);
        app.released(strip.0, strip.1);
        let open = app.editor.as_ref().expect("an all-day event");
        assert!(open.editor.all_day && open.editor.start.date == TODAY);
    }

    #[test]
    fn the_year_leads_to_a_month_by_its_name_and_to_a_day_by_its_number() {
        let mut app = app_with(&[("Dentista", TODAY, 15)]);
        app.key(KEY_1 + 3, CTRL);
        settle(&mut app);
        let year = app.layout.year.as_ref().unwrap();
        assert_eq!(year.mark(TODAY), Some(0xFF_0A84FF));
        let march = year.month(Date::new(2026, 3, 1)).unwrap().title;
        click(&mut app, (march.x + 10.0, march.center_y()));
        assert_eq!(
            (app.state.view, app.period, app.state.selected),
            (CalendarView::Month, Date::new(2026, 3, 1), TODAY)
        );
        app.key(KEY_1 + 3, CTRL);
        settle(&mut app);
        let day = Date::new(2026, 5, 14);
        let rect = app.layout.year.as_ref().unwrap().day(day).unwrap();
        click(&mut app, center(rect));
        assert_eq!(
            (app.state.view, app.period, app.state.selected),
            (CalendarView::Day, day, day)
        );
        // The year turns a whole year at a time, the selected day staying.
        app.key(KEY_1 + 3, CTRL);
        let at = center(app.layout.nav_forward);
        click(&mut app, at);
        assert_eq!(
            (app.period, app.state.selected),
            (Date::new(2027, 1, 1), day)
        );
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn the_clock_wakes_each_minute_only_while_todays_hours_are_on_show() {
        let mut app = app_with(&[]);
        app.update_watch(false);
        assert!(!app.minute_ticks, "the month has no line for now");
        app.key(KEY_1 + 1, CTRL);
        app.update_watch(false);
        assert!(app.minute_ticks, "this week shows now");
        app.update_watch(true);
        assert!(!app.minute_ticks, "minimized, nothing ticks");
        app.update_watch(false);
        let at = center(app.layout.nav_forward);
        click(&mut app, at);
        app.update_watch(false);
        assert!(!app.minute_ticks, "next week has no now");
        // While it shows, a minute later redraws the page and nothing else.
        app.key(KEY_T, NO_MODS);
        settle(&mut app);
        app.take_damage();
        app.state.now = TimeOfDay::new(10, 29);
        app.refresh_today();
        assert_eq!(app.damage, Damage::Pane);
    }

    /// Adds an alarm to the app's data, armed at nine this morning.
    fn add_alarm(
        app: &mut CalendarApp,
        label: &str,
        time: (u8, u8),
        days: WeekdaySet,
        enabled: bool,
    ) -> ItemId {
        let id = app.data.new_id();
        app.data.alarms.push(Alarm {
            id,
            label: label.into(),
            time: TimeOfDay::new(time.0, time.1),
            days,
            enabled,
            armed_at: TODAY.at(9, 0),
            ..Alarm::default()
        });
        app.update_layout();
        id
    }

    fn show_alarms(app: &mut CalendarApp) {
        let row = center(app.layout.section_rows[1].rect);
        click(app, row);
        assert_eq!(app.section, Section::Alarms);
    }

    #[test]
    fn the_alarm_editor_makes_an_alarm_that_the_list_shows_and_its_switch_turns_off() {
        let mut app = app_with(&[]);
        show_alarms(&mut app);
        let list = app.layout.alarms.as_ref().unwrap();
        assert!(list.empty.is_some() && list.rows.is_empty());
        assert_eq!(app.layout.focus_order(), vec![Hit::Add]);

        let add = center(app.layout.add);
        click(&mut app, add);
        let editor = app.alarm_editor.as_ref().unwrap();
        // Made at half past ten, a new alarm rings at the next five minutes.
        assert_eq!(editor.value, TimeOfDay::new(10, 35));
        assert_eq!(editor.focus, AlarmField::Time);
        let card = app.layout.alarms.as_ref().unwrap().editor.clone().unwrap();

        // The time takes what is typed over it.
        type_text(&mut app, "6:45");
        let label = card.field(AlarmField::Label).unwrap();
        click(&mut app, (label.x + 10.0, label.center_y()));
        assert_eq!(app.alarm_editor.as_ref().unwrap().focus, AlarmField::Label);
        assert_eq!(
            app.alarm_editor.as_ref().unwrap().value,
            TimeOfDay::new(6, 45)
        );
        type_text(&mut app, "Acordar");
        for day in [Weekday::Monday, Weekday::Wednesday] {
            let at = center(card.field(AlarmField::Day(day)).unwrap());
            click(&mut app, at);
        }
        // The sound chooser opens a pop-up list; pick the second sound via keyboard.
        let sound = card.field(AlarmField::Sound).unwrap();
        click(&mut app, center(sound));
        assert!(app.popup_is_open());
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::ENTER, NO_MODS);
        assert!(!app.popup_is_open());
        assert_eq!(app.alarm_editor.as_ref().unwrap().sound, 2);
        let snooze = center(card.field(AlarmField::Snooze).unwrap());
        app.pointer_moved(snooze.0, snooze.1, NO_MODS);
        assert!(app.pressed(snooze.0, snooze.1, NO_MODS, false).capture);
        assert!(app.released(snooze.0, snooze.1).release);
        assert!(!app.alarm_editor.as_ref().unwrap().snooze);
        assert!(app.needs_frame(false), "the knob slides over");
        settle(&mut app);
        assert!(!app.needs_frame(false), "and stops");

        let save = center(card.field(AlarmField::Save).unwrap());
        click(&mut app, save);
        assert!(app.alarm_editor.is_none());
        let alarm = app.data.alarms[0].clone();
        assert_eq!(alarm.label, "Acordar");
        assert_eq!(alarm.time, TimeOfDay::new(6, 45));
        assert_eq!(
            alarm.days,
            WeekdaySet::EMPTY
                .toggled(Weekday::Monday)
                .toggled(Weekday::Wednesday)
        );
        assert_eq!((alarm.sound, alarm.snooze), (2, false));
        assert!(alarm.enabled);
        assert_eq!(alarm.armed_at, TODAY.at(10, 30));
        let row = app.layout.alarms.as_ref().unwrap().rows[0];
        assert_eq!(row.id, alarm.id);

        // Its switch turns it off and back on, and the knob comes to rest each time.
        click(&mut app, center(row.switch));
        assert!(!app.data.alarms[0].enabled);
        assert!(app.needs_frame(false));
        settle(&mut app);
        assert!(!app.needs_frame(false));
        click(&mut app, center(row.switch));
        assert!(app.data.alarms[0].enabled);
        settle(&mut app);

        // A click on the card opens it; a click outside with nothing changed leaves it be.
        app.data.alarms[0].enabled = false;
        click(&mut app, (row.rect.x + 30.0, row.rect.center_y()));
        assert_eq!(app.alarm_editor.as_ref().unwrap().id, Some(alarm.id));
        let pane = app.layout.pane;
        click(&mut app, (pane.x + 4.0, pane.bottom() - 4.0));
        assert!(app.alarm_editor.is_none());
        assert!(!app.data.alarms[0].enabled, "an untouched alarm stays off");
    }

    #[test]
    fn the_keyboard_walks_the_alarms_opens_one_and_deletes_another() {
        let mut app = app_with(&[]);
        let first = add_alarm(&mut app, "Acordar", (6, 45), WeekdaySet::WEEKDAYS, true);
        let second = add_alarm(&mut app, "", (8, 30), WeekdaySet::WEEKENDS, true);
        show_alarms(&mut app);
        assert_eq!(
            app.layout.focus_order(),
            vec![
                Hit::Add,
                Hit::Alarm(AlarmHit::Row(first)),
                Hit::Alarm(AlarmHit::Switch(first)),
                Hit::Alarm(AlarmHit::Row(second)),
                Hit::Alarm(AlarmHit::Switch(second)),
            ]
        );
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::DOWN, NO_MODS);
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::Alarm(AlarmHit::Row(second)))
        );
        // Space on a switch flips it.
        app.key(vk::TAB, NO_MODS);
        app.key(vk::SPACE, NO_MODS);
        assert!(!app.data.alarm(second).unwrap().enabled);
        // Enter on a card opens it; Up and Enter in the editor change and save it.
        app.key(vk::UP, NO_MODS);
        app.key(vk::UP, NO_MODS);
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::Alarm(AlarmHit::Row(first)))
        );
        app.key(vk::ENTER, NO_MODS);
        assert_eq!(app.alarm_editor.as_ref().unwrap().id, Some(first));
        app.key(vk::UP, NO_MODS);
        app.key(vk::ENTER, NO_MODS);
        assert!(app.alarm_editor.is_none());
        assert_eq!(app.data.alarm(first).unwrap().time, TimeOfDay::new(6, 50));
        // Delete takes the focused alarm away.
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::DELETE, NO_MODS);
        assert!(app.data.alarm(second).is_none());
        assert_eq!(app.layout.alarms.as_ref().unwrap().rows.len(), 1);
        // Ctrl+N opens a new one; Esc makes nothing.
        app.key(KEY_N, CTRL);
        assert!(app.alarm_editor.as_ref().unwrap().id.is_none());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.alarm_editor.is_none());
        assert_eq!(app.data.alarms.len(), 1);
    }

    #[test]
    fn a_one_time_alarm_that_rang_is_off_and_the_list_ticks_only_with_one_ahead() {
        let mut app = app_with(&[]);
        let once = add_alarm(&mut app, "Remédio", (9, 15), WeekdaySet::EMPTY, true);
        show_alarms(&mut app);
        app.update_watch(false);
        assert!(app.minute_ticks, "\"rings in\" counts down");

        // The shell rang it: the file says so, and the app reads it when told.
        let dir = std::env::temp_dir().join(format!("mako-alarms-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(store::RUNTIME_FILE);
        let mut rang = Runtime::default();
        rang.alarm_fired.insert(once, TODAY.at(9, 15));
        store::save(&path, &rang).unwrap();
        app.runtime_path = Some(path);
        app.take_damage();
        app.reload_runtime();
        assert_eq!(app.runtime, rang);
        assert_eq!(app.damage, Damage::Pane);
        assert!(!app.data.alarm(once).unwrap().is_active(&app.runtime));
        app.update_watch(false);
        assert!(!app.minute_ticks, "nothing left to count down");
        let _ = std::fs::remove_dir_all(&dir);

        // Its switch arms it again from now: it rings once more, tomorrow at 9:15.
        let row = app.layout.alarms.as_ref().unwrap().rows[0];
        click(&mut app, center(row.switch));
        let alarm = app.data.alarm(once).unwrap();
        assert!(alarm.is_active(&app.runtime));
        assert_eq!(
            alarm.next_ring(&app.runtime, TODAY.at(10, 30)),
            Some(TODAY.add_days(1).at(9, 15))
        );

        // Leaving the section with the editor open keeps what was typed.
        app.key(KEY_N, CTRL);
        type_text(&mut app, "7:00");
        app.show_section(Section::Calendar);
        assert!(app.alarm_editor.is_none());
        assert_eq!(app.data.alarms.len(), 2);
        assert_eq!(app.data.alarms[1].time, TimeOfDay::new(7, 0));
    }

    /// Runs every spring of `app` as frames would, from `now`, until it asks for no more frames;
    /// returns the frames run and the widest repaint after the first.
    fn run_frames(app: &mut CalendarApp, mut now: Instant) -> (u32, i32) {
        let (mut frames, mut widest) = (0, 0);
        while app.needs_frame(false) {
            now += Duration::from_millis(8);
            app.step_motion(now);
            if let Some(rect) = app.take_damage()
                && frames > 0
            {
                widest = widest.max(rect.width);
            }
            frames += 1;
            assert!(frames < 400, "the window never stopped asking for frames");
        }
        (frames, widest)
    }

    #[test]
    fn glass_buttons_light_up_under_the_pointer_repaint_only_themselves_and_stop() {
        let mut app = app_with(&[]);
        let start = Instant::now();
        app.step_motion(start);
        let _ = app.take_damage();
        assert!(!app.needs_frame(false), "a still window asks for nothing");
        let today = center(app.layout.today);
        app.pointer_moved(today.0, today.1, NO_MODS);
        assert!(app.needs_frame(false));
        let (frames, widest) = run_frames(&mut app, start);
        assert!(frames > 3, "the light eases in over a few frames: {frames}");
        assert!(
            widest < app.size.0 as i32 / 4,
            "only the button's neighbourhood repaints while it eases: {widest}px"
        );
        assert_eq!(app.buttons.motion(Hit::Today).hover, 1.0);
        assert!(!app.buttons.is_moving());

        // Held, it swells; let go, it springs back and the period goes to today.
        app.pressed(today.0, today.1, NO_MODS, false);
        let (_, _) = run_frames(&mut app, start + Duration::from_secs(5));
        assert_eq!(app.buttons.motion(Hit::Today).press, 1.0);
        app.released(today.0, today.1);
        run_frames(&mut app, start + Duration::from_secs(10));
        assert_eq!(app.buttons.motion(Hit::Today).press, 0.0);
        // The pointer leaves the window: the light fades out and the window is still again.
        app.pointer_left();
        run_frames(&mut app, start + Duration::from_secs(15));
        assert_eq!(app.buttons.motion(Hit::Today), Default::default());
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn the_view_switchers_pill_glides_to_the_view_chosen_and_stops() {
        let mut app = app_with(&[]);
        let start = Instant::now();
        app.step_motion(start);
        let month = app.layout.rect_of(Hit::View(CalendarView::Month)).unwrap();
        assert_eq!(app.pill.motion().unwrap().center, month.center_x());
        let week = app.layout.rect_of(Hit::View(CalendarView::Week)).unwrap();
        let at = center(week);
        app.pointer_moved(at.0, at.1, NO_MODS);
        app.pressed(at.0, at.1, NO_MODS, false);
        app.released(at.0, at.1);
        assert_eq!(app.state.view, CalendarView::Week);
        let mut now = start;
        let mut liquid = 0.0f32;
        loop {
            now += Duration::from_millis(8);
            app.step_motion(now);
            liquid = liquid.max(app.pill.motion().unwrap().morph);
            if !app.pill.is_moving() {
                break;
            }
            assert!(
                now < start + Duration::from_secs(2),
                "the pill never came to rest"
            );
        }
        assert!(liquid > 0.5, "it is a lens on its way: {liquid}");
        run_frames(&mut app, now);
        let rest = app.pill.motion().unwrap();
        let week = app.layout.rect_of(Hit::View(CalendarView::Week)).unwrap();
        assert_eq!(rest.center, week.center_x());
        assert_eq!(rest.morph, 0.0, "it condenses back into a solid pill");
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn a_day_of_the_alarm_editor_bounces_when_turned_on_and_from_the_keyboard() {
        let mut app = app_with(&[]);
        app.show_section(Section::Alarms);
        app.new_alarm();
        let start = Instant::now();
        run_frames(&mut app, start);
        let day = Hit::Alarm(AlarmHit::Field(AlarmField::Day(Weekday::Thursday)));
        app.activate(day);
        assert!(app.buttons.is_moving(), "turning it on kicks it");
        let mut now = start;
        let mut bounce = 0.0f32;
        for _ in 0..12 {
            now += Duration::from_millis(8);
            app.step_motion(now);
            bounce = bounce.max(app.buttons.motion(day).pop);
        }
        assert!(bounce > 0.1, "it bounces: {bounce}");
        run_frames(&mut app, now);
        assert_eq!(app.buttons.motion(day).pop, 0.0);
        // Space on the focused day turns it off, with the same bounce.
        app.with_alarm_editor(|editor, _| {
            editor.focus_on(AlarmField::Day(Weekday::Thursday));
            EditorOutcome::Redraw
        });
        app.key(vk::SPACE, NO_MODS);
        assert!(app.buttons.is_moving());
        run_frames(&mut app, now + Duration::from_secs(5));
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn an_editors_card_fades_in_growing_a_touch_fades_out_and_stops() {
        let mut app = app_with(&[]);
        let (w, h, _) = app.size;
        let whole = ScreenRect::new(0, 0, w as i32, h as i32);
        app.render(whole, true);
        let day = Date::new(2026, 12, 16);
        app.new_event(day);
        let pop = app.card_pop.as_ref().expect("the card fades in");
        let (start_rect, start_alpha) = pop.placed();
        let card = app.layout.editor.as_ref().unwrap().card;
        // It starts a touch smaller, about its own centre, where it will be: not out of its day.
        assert_eq!(start_alpha, 0.0);
        assert!((start_rect.width / card.width - CardPop::START_SIZE).abs() < 0.01);
        assert!((start_rect.center_x() - card.center_x()).abs() < 1.0);
        assert!((start_rect.center_y() - card.center_y()).abs() < 1.0);
        // The first frame draws the card once, then carries it.
        let rect = app.take_damage().unwrap();
        app.render(rect, true);
        assert!(!app.card_pop.as_ref().unwrap().pixels.is_empty());
        let start = Instant::now();
        let mut now = start;
        let (mut largest, mut alpha) = (0.0f32, 0.0f32);
        while app.card_pop.is_some() {
            now += Duration::from_millis(8);
            app.step_motion(now);
            if let Some(rect) = app.take_damage() {
                app.render(rect, true);
            }
            if let Some(pop) = &app.card_pop {
                let (rect, now_alpha) = pop.placed();
                assert!(now_alpha >= alpha, "it only fades in");
                (largest, alpha) = (largest.max(rect.width), now_alpha);
            }
            assert!(
                now < start + Duration::from_secs(2),
                "the card never opened"
            );
        }
        assert!(
            largest <= card.width + 0.01,
            "it does not swing past its size"
        );
        assert!(app.editor.is_some());
        run_frames(&mut app, now);
        // Escape closes it: it only fades out, where it is, and the window is still.
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.editor.is_none());
        let pop = app.card_pop.as_ref().expect("the card fades out");
        assert!(!pop.opening && !pop.pixels.is_empty());
        let mut now = now + Duration::from_secs(5);
        while let Some(pop) = &app.card_pop {
            assert_eq!(pop.placed().0, card, "closing, it keeps its place and size");
            now += Duration::from_millis(8);
            app.step_motion(now);
        }
        run_frames(&mut app, now);
        assert!(!app.needs_frame(false));
    }

    /// Paints `app` frame by frame, as the window does, until it is still; returns what each
    /// frame drew afresh into the page.
    fn paint_frames(app: &mut CalendarApp, mut now: Instant) -> Vec<Option<ScreenRect>> {
        let mut drawn = Vec::new();
        while app.needs_frame(false) {
            now += Duration::from_millis(8);
            app.step_motion(now);
            if let Some(damage) = app.take_frame() {
                drawn.push(damage.draw);
                app.render_frame(damage, true);
            }
            assert!(
                drawn.len() < 400,
                "the window never stopped asking for frames"
            );
        }
        drawn
    }

    /// The frame on show is the one a whole repaint draws: nothing left behind.
    fn assert_matches_a_whole_repaint(app: &mut CalendarApp) {
        let shown = app.frame.clone();
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        let stale: Vec<(usize, usize)> = shown
            .iter()
            .zip(&app.frame)
            .enumerate()
            .filter(|&(_, (a, b))| {
                (0..4).any(|byte| ((a >> (byte * 8)) & 0xFF).abs_diff((b >> (byte * 8)) & 0xFF) > 3)
            })
            .map(|(i, _)| (i % w as usize, i / w as usize))
            .collect();
        let corners = stale.iter().fold(
            (usize::MAX, usize::MAX, 0, 0),
            |(x0, y0, x1, y1), &(x, y)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        );
        assert!(
            stale.is_empty(),
            "{} pixels the frames left behind, in {corners:?}",
            stale.len()
        );
    }

    #[test]
    fn a_card_grows_and_shrinks_over_the_page_drawn_once_and_lands_as_it_is_drawn() {
        for alarm in [false, true] {
            let mut app = app_with(&[]);
            let day = Date::new(2026, 12, 16);
            if alarm {
                app.show_section(Section::Alarms);
            } else {
                app.select(day);
            }
            let start = Instant::now();
            run_frames(&mut app, start);
            let (w, h, _) = app.size;
            app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
            let _ = app.take_frame();
            if alarm {
                app.new_alarm();
            } else {
                app.new_event(day);
            }
            // The first frame draws the page and takes the card: it has not grown yet, so the
            // time that took is not a jump in its growth.
            let now = start + Duration::from_secs(5);
            app.step_motion(now);
            let first = app.take_frame().unwrap();
            assert!(first.draw.is_some());
            app.render_frame(first, true);
            assert_eq!(app.card_pop.as_ref().unwrap().progress, 0.0);
            let drawn = paint_frames(&mut app, now);
            let (last, moving) = drawn.split_last().unwrap();
            assert!(
                moving.iter().all(Option::is_none),
                "alarm={alarm}: the page is drawn again while the card moves: {moving:?}"
            );
            assert!(last.is_some(), "landed, the editor is drawn into the page");
            assert_matches_a_whole_repaint(&mut app);
            // Shut, the page is drawn once without it and the card shrinks over it.
            app.key(vk::ESCAPE, NO_MODS);
            assert!(app.card_pop.is_some());
            let drawn = paint_frames(&mut app, now + Duration::from_secs(5));
            assert!(drawn[0].is_some());
            assert!(
                drawn[1..].iter().all(Option::is_none),
                "alarm={alarm}: {drawn:?}"
            );
            assert_matches_a_whole_repaint(&mut app);
        }
    }

    #[test]
    fn a_section_fades_over_the_next_drawn_once_and_the_sidebar_redraws_only_its_pills() {
        let mut app = app_with(&[]);
        let start = Instant::now();
        run_frames(&mut app, start);
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        let _ = app.take_frame();
        app.show_section(Section::Alarms);
        let drawn = paint_frames(&mut app, start + Duration::from_secs(5));
        assert!(drawn[0].is_some());
        let pane_x = app.layout.pane.x.ceil() as i32;
        for rect in drawn[1..].iter().flatten() {
            assert!(
                rect.x + rect.width <= pane_x && rect.height < h as i32 / 3,
                "only a strip of the sidebar is drawn while the pane fades: {rect:?}"
            );
        }
        assert_matches_a_whole_repaint(&mut app);
    }

    type OpenCard = fn(&mut CalendarApp);

    /// Opens the card of each section that has one, by the way the user does.
    const CARDS: [(Section, OpenCard); 3] = [
        (Section::Calendar, |app| {
            app.new_event(Date::new(2026, 12, 16))
        }),
        (Section::Alarms, CalendarApp::new_alarm),
        (Section::WorldClock, CalendarApp::open_picker),
    ];

    /// An app showing `section`, at rest and painted.
    fn painted_app(section: Section, interface: shell_core::InterfaceTheme) -> CalendarApp {
        let mut app = app_with(&[]);
        // The cities show the time: a minute that turns mid-test is not a frame gone wrong.
        app.now_ms = || 1_797_000_000_000;
        app.set_appearance(Appearance {
            interface,
            ..Appearance::default()
        });
        app.show_section(section);
        run_frames(&mut app, Instant::now());
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        app
    }

    /// A point of the open card between its controls, where it is picked up.
    fn card_grip(app: &CalendarApp) -> (f32, f32) {
        let card = app.open_card().unwrap();
        let (x, y) = (card.x + 4.0, card.y + 20.0);
        assert!(matches!(
            app.layout.hit(x, y),
            Some(
                Hit::Editor(EditorHit::Card)
                    | Hit::Alarm(AlarmHit::Card)
                    | Hit::World(WorldHit::Card)
            )
        ));
        (x, y)
    }

    #[test]
    fn every_card_is_carried_over_the_window_with_live_glass_and_stays_where_it_is_put() {
        for (section, open) in CARDS {
            for interface in [
                shell_core::InterfaceTheme::Light,
                shell_core::InterfaceTheme::Dark,
            ] {
                carry_the_card(painted_app(section, interface), open);
            }
        }
    }

    fn carry_the_card(mut app: CalendarApp, open: OpenCard) {
        let start = Instant::now();
        let (_, h, _) = app.size;
        open(&mut app);
        paint_frames(&mut app, start + Duration::from_secs(5));
        let card = app.open_card().unwrap();
        let (x, y) = card_grip(&app);
        assert!(
            app.pressed(x, y, NO_MODS, false).capture,
            "held while it is carried"
        );
        // A wobble of the hand is a click, not a drag.
        app.pointer_moved(x + 1.0, y, NO_MODS);
        assert!(app.card_drag.is_none());
        // Picked up: where it rested is drawn once, without it.
        app.pointer_moved(x - 30.0, y + 10.0, NO_MODS);
        assert!(app.card_drag.is_some());
        let first = app.take_frame().unwrap();
        assert!(first.draw.is_some());
        app.render_frame(first, true);
        // Carried, it is drawn over the page as it was drawn: the page is not drawn again.
        for step in 1..=10 {
            app.pointer_moved(x - 30.0 - step as f32 * 5.0, y + 10.0, NO_MODS);
            let frame = app.take_frame().unwrap();
            assert_eq!(frame.draw, None);
            app.render_frame(frame, true);
        }
        // Its glass shows what it is over now, as the page drawn with the card there does.
        let carried = app.card_drag.take();
        assert_matches_a_whole_repaint(&mut app);
        app.card_drag = carried;
        app.released(x - 80.0, y + 10.0);
        assert!(app.card_drag.is_none());
        let moved = app.open_card().unwrap();
        assert_eq!((moved.x, moved.y), (card.x - 80.0, card.y + 10.0));
        assert_eq!(
            card_grip(&app),
            (x - 80.0, y + 10.0),
            "its controls go with it"
        );
        let frame = app.take_frame().unwrap();
        app.render_frame(frame, true);
        assert_matches_a_whole_repaint(&mut app);
        // Flung far off, it stays inside the window.
        let (x, y) = card_grip(&app);
        app.pressed(x, y, NO_MODS, false);
        app.pointer_moved(x - 5000.0, y + 5000.0, NO_MODS);
        app.released(x - 5000.0, y + 5000.0);
        let kept = app.open_card().unwrap();
        assert!(kept.x >= 0.0 && kept.bottom() <= h as f32, "{kept:?}");
        // Opened again, it is back where it opens.
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.open_card().is_none());
        run_frames(&mut app, start + Duration::from_secs(20));
        open(&mut app);
        assert_eq!(app.open_card().unwrap(), card);
    }

    #[test]
    fn a_card_put_over_the_sidebar_covers_it_and_whatever_repaints_under_it() {
        for (section, open) in CARDS {
            for interface in [
                shell_core::InterfaceTheme::Light,
                shell_core::InterfaceTheme::Dark,
            ] {
                let mut app = painted_app(section, interface);
                let (w, _, _) = app.size;
                let bare = app.frame.clone();
                open(&mut app);
                paint_frames(&mut app, Instant::now() + Duration::from_secs(5));
                let (x, y) = card_grip(&app);
                app.pressed(x, y, NO_MODS, false);
                // Into the corner, over the window's buttons.
                app.pointer_moved(x - 3000.0, y - 3000.0, NO_MODS);
                paint_frames(&mut app, Instant::now() + Duration::from_secs(10));
                app.released(x - 3000.0, y - 3000.0);
                paint_frames(&mut app, Instant::now() + Duration::from_secs(15));
                let card = app.open_card().unwrap();
                let edge = app.layout.pane.x;
                assert!(card.x < edge && card.right() > edge, "{card:?}");
                // It is on the sidebar, not under it.
                let covered = (card.y as usize + 20..card.bottom() as usize - 20)
                    .flat_map(|y| {
                        (card.x as usize + 20..edge as usize).map(move |x| y * w as usize + x)
                    })
                    .filter(|&at| app.frame[at] != bare[at])
                    .count();
                let area = (card.height as usize - 40) * (edge as usize - card.x as usize - 20);
                assert!(covered * 10 > area * 9, "{covered} of {area}");
                assert_matches_a_whole_repaint(&mut app);
                // What lies under it repaints without painting over it, nor leaving a seam.
                for part in [Damage::Sidebar, Damage::Pane, Damage::Lights, Damage::Full] {
                    app.damage = part;
                    let frame = app.take_frame().unwrap();
                    app.render_frame(frame, true);
                    assert_matches_a_whole_repaint(&mut app);
                }
                // The pointer finds the card there, not the window's buttons or the sidebar.
                let close = app.layout.lights.close;
                let (x, y) = (close.center_x(), close.center_y());
                assert!(card.contains(x, y));
                assert_eq!(app.chrome_hit_test(x, y), ChromeHitTarget::Client);
                app.pressed(x, y, NO_MODS, false);
                assert_eq!(app.released(x, y).chrome, None);
                assert!(app.open_card().is_some() && app.section == section);
                // Closing, it leaves the sidebar as it was.
                app.key(vk::ESCAPE, NO_MODS);
                if app.open_card().is_some() {
                    app.key(vk::ESCAPE, NO_MODS);
                }
                paint_frames(&mut app, Instant::now() + Duration::from_secs(20));
                assert!(app.open_card().is_none());
                assert_matches_a_whole_repaint(&mut app);
            }
        }
    }

    #[test]
    fn the_alarm_editor_fades_in_and_a_card_closing_mid_way_fades_out_from_where_it_was() {
        let mut app = app_with(&[]);
        app.show_section(Section::Alarms);
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        app.new_alarm();
        let pop = app.card_pop.as_ref().expect("the alarm editor fades in");
        assert!(pop.veil.is_some(), "the veil behind it fades in with it");
        let rect = app.take_damage().unwrap();
        app.render(rect, true);
        let start = Instant::now();
        for frame in 1..=6 {
            app.step_motion(start + Duration::from_millis(8 * frame));
        }
        let midway = app.card_pop.as_ref().unwrap().progress;
        assert!(midway > 0.1 && midway < 0.95, "{midway}");
        let placed = app.card_pop.as_ref().unwrap().placed();
        app.key(vk::ESCAPE, NO_MODS);
        let pop = app.card_pop.as_ref().unwrap();
        assert!(!pop.opening);
        assert_eq!(
            pop.placed(),
            placed,
            "it fades out from where it was, with no jump"
        );
        run_frames(&mut app, start + Duration::from_secs(1));
        assert!(app.card_pop.is_none() && app.alarm_editor.is_none());
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn the_selected_days_tile_and_circle_glide_to_the_next_day_and_stop() {
        let mut app = app_with(&[]);
        let start = Instant::now();
        run_frames(&mut app, start);
        let from = app.state.selected;
        assert!(!app.selection.is_moving());
        app.key(vk::RIGHT, NO_MODS);
        let to = app.state.selected;
        assert_eq!(to, from.add_days(1));
        let mut now = start + Duration::from_secs(1);
        app.step_motion(now);
        assert!(app.selection.is_moving() && app.mini_selection.is_moving());
        let cell = app.layout.cell(to).unwrap();
        let tile = inset_rect(cell, (2.0 * app.layout.scale).round());
        let mut widest = 0.0f32;
        while app.selection.is_moving() {
            now += Duration::from_millis(8);
            app.step_motion(now);
            let _ = app.take_damage();
            widest = widest.max(app.selection.drawn().unwrap().width);
            assert!(
                now < start + Duration::from_secs(3),
                "the tile never landed"
            );
        }
        assert!(widest > tile.width, "it stretches as it glides: {widest}");
        assert_eq!(
            app.selection.drawn(),
            Some(tile),
            "it lands exactly on the day"
        );
        let mini = app
            .layout
            .mini
            .days
            .iter()
            .find(|(day, _)| *day == to)
            .unwrap()
            .1;
        run_frames(&mut app, now);
        assert_eq!(
            app.mini_selection.drawn(),
            Some(mini_circle(mini, app.layout.scale))
        );
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn a_section_change_the_agenda_and_the_small_month_fade_and_then_rest() {
        let mut app = app_with(&[("Café", Date::new(2026, 12, 7), 9)]);
        let (w, h, _) = app.size;
        let whole = ScreenRect::new(0, 0, w as i32, h as i32);
        app.render(whole, true);
        let start = Instant::now();
        // Another day: its agenda crossfades in.
        app.select(app.state.selected.add_days(1));
        assert!(app.fades.iter().any(|fade| fade.kind == FadeKind::Agenda));
        // The small month turned: the old one slides out to the left, the new one in.
        app.turn_mini(1);
        let slide = app.mini_slide.as_ref().expect("the small month slides");
        assert_eq!(slide.direction, 1.0, "later months come from the right");
        run_frames(&mut app, start);
        assert!(app.fades.is_empty() && app.mini_slide.is_none());
        // Another section: the pane fades over the new one.
        app.render(whole, true);
        app.show_section(Section::Alarms);
        assert_eq!(app.fades.len(), 1);
        assert_eq!(app.fades[0].kind, FadeKind::Section);
        let mut now = start + Duration::from_secs(2);
        for _ in 0..4 {
            now += Duration::from_millis(8);
            app.step_motion(now);
            if let Some(rect) = app.take_damage() {
                app.render(rect, true);
            }
        }
        let midway = app.fades[0].progress;
        assert!(midway > 0.05 && midway < 0.98, "{midway}");
        run_frames(&mut app, now);
        assert!(app.fades.is_empty());
        assert!(!app.needs_frame(false));
    }

    /// Runs the buttons' springs (and the view switcher's pill) until they are still.
    fn settle_buttons(app: &mut CalendarApp) {
        let mut now = Instant::now();
        app.step_buttons(now);
        for _ in 0..400 {
            if !app.buttons.is_moving() && !app.pill.is_moving() {
                return;
            }
            now += Duration::from_millis(8);
            app.step_buttons(now);
        }
        panic!("the buttons never came to rest");
    }

    /// Runs the buttons' springs for `frames` frames of 8 ms.
    fn step_buttons_for(app: &mut CalendarApp, frames: u32) {
        let mut now = Instant::now();
        for _ in 0..frames {
            now += Duration::from_millis(8);
            app.step_buttons(now);
        }
    }

    /// 10:30 on `TODAY` in Brasília (13:30 UTC), in milliseconds since the Unix epoch.
    const NOW_MS: u64 = 1_796_650_200_000;

    thread_local! {
        /// The test's clock, to the millisecond: each test moves its own.
        static TEST_MS: Cell<u64> = const { Cell::new(NOW_MS) };
    }

    fn test_ms() -> u64 {
        TEST_MS.with(Cell::get)
    }

    fn set_now(ms: u64) {
        TEST_MS.with(|now| now.set(ms));
    }

    fn advance(ms: u64) {
        TEST_MS.with(|now| now.set(now.get() + ms));
    }

    /// Brasília locally (UTC−3), and the zones of a few cities, all off daylight saving.
    fn test_zones(zone: Option<&str>, _: u64) -> Option<i32> {
        match zone {
            None | Some("E. South America Standard Time") => Some(-180),
            Some("Tokyo Standard Time") => Some(540),
            Some("GMT Standard Time") => Some(0),
            Some("Pacific Standard Time") => Some(-480),
            Some("India Standard Time") => Some(330),
            _ => None,
        }
    }

    /// Brasília locally; every other zone as Windows has it at that moment.
    fn snapshot_zones(zone: Option<&str>, utc_ms: u64) -> Option<i32> {
        match zone {
            None => Some(-180),
            zone => zones::zone_offset(zone, utc_ms),
        }
    }

    /// An app on the test's millisecond clock and zones.
    fn clock_app() -> CalendarApp {
        set_now(NOW_MS);
        let mut app = app_with(&[]);
        app.now_ms = test_ms;
        app.zones = test_zones;
        app
    }

    fn timer_button(app: &CalendarApp, id: ItemId, primary: bool) -> (f32, f32) {
        let row = app.layout.timers.as_ref().unwrap().row(id).unwrap();
        center(if primary { row.primary } else { row.secondary })
    }

    fn deadline(app: &CalendarApp) -> Option<u64> {
        app.watch.0.lock().unwrap().deadline_ms
    }

    #[test]
    fn a_timer_starts_from_its_card_or_a_shortcut_and_its_buttons_follow_it() {
        let mut app = clock_app();
        app.show_section(Section::Timer);
        let duration = Some(Hit::Timer(TimerHit::Composer(ComposerField::Duration)));

        // "+" puts the keyboard in the duration with its text selected: typing replaces it.
        let at = center(app.layout.add);
        click(&mut app, at);
        assert_eq!(app.state.keyboard_focus, duration);
        type_text(&mut app, "1:30");
        app.key(vk::TAB, NO_MODS);
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::Timer(TimerHit::Composer(ComposerField::Label)))
        );
        type_text(&mut app, "Chá");
        app.key(vk::ENTER, NO_MODS);
        let tea = app.data.timers[0].clone();
        assert_eq!((tea.label.as_str(), tea.duration_ms), ("Chá", 90_000));
        assert_eq!(
            tea.state,
            TimerState::Running {
                ends_at_ms: NOW_MS + 90_000
            }
        );
        assert_eq!(app.composer.label.text(), "", "the name is for one timer");

        // A shortcut starts one at once, on top.
        let five = app.layout.timers.as_ref().unwrap().composer.presets[1];
        click(&mut app, center(five));
        assert_eq!(app.data.timers.len(), 2);
        assert_eq!(app.data.timers[0].duration_ms, 5 * 60_000);

        // Text that is no duration turns red and keeps the keyboard; an edit clears it.
        app.composer.duration.set_text("abc");
        let start = app.layout.timers.as_ref().unwrap().composer.start;
        click(&mut app, center(start));
        assert!(app.composer.invalid);
        assert_eq!(app.data.timers.len(), 2);
        assert_eq!(app.state.keyboard_focus, duration);
        type_text(&mut app, "2");
        assert!(!app.composer.invalid);
        app.key(vk::UP, NO_MODS);
        assert_eq!(app.composer.duration.text(), "03:00");
        app.key(vk::ESCAPE, NO_MODS);
        assert_eq!(app.state.keyboard_focus, None);

        // Pause keeps what is left; Resume runs it out from now; Cancel stops it whole.
        advance(30_000);
        let at = timer_button(&app, tea.id, true);
        click(&mut app, at);
        assert_eq!(
            app.data.timer(tea.id).unwrap().state,
            TimerState::Paused {
                remaining_ms: 60_000
            }
        );
        advance(10_000);
        let at = timer_button(&app, tea.id, true);
        click(&mut app, at);
        assert_eq!(
            app.data.timer(tea.id).unwrap().state,
            TimerState::Running {
                ends_at_ms: test_ms() + 60_000
            }
        );
        let at = timer_button(&app, tea.id, false);
        click(&mut app, at);
        assert_eq!(app.data.timer(tea.id).unwrap().state, TimerState::Idle);
        // Stopped, its other button deletes it; Delete does it from the keyboard.
        let at = timer_button(&app, tea.id, false);
        click(&mut app, at);
        assert!(app.data.timer(tea.id).is_none());
        app.key(vk::DOWN, NO_MODS);
        let left = app.data.timers[0].id;
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::Timer(TimerHit::Primary(left)))
        );
        app.key(vk::DELETE, NO_MODS);
        assert!(app.data.timers.is_empty());
        assert_eq!(app.state.keyboard_focus, None);
    }

    #[test]
    fn running_timers_wake_the_window_only_at_their_next_change_and_only_on_show() {
        let mut app = clock_app();
        app.show_section(Section::Timer);
        settle(&mut app);
        app.update_watch(false);
        assert_eq!(deadline(&app), None, "no timer, no wake");
        assert!(!app.needs_frame(false));

        let one = app.layout.timers.as_ref().unwrap().composer.presets[0];
        click(&mut app, center(one));
        let id = app.data.timers[0].id;
        // The shortcut's glass settles; then only the timer wakes the window.
        settle(&mut app);
        app.take_damage();
        app.update_watch(false);
        // Its ring loses a pixel every few hundred milliseconds; its seconds, every second.
        let next = deadline(&app).unwrap();
        assert!(next > NOW_MS && next <= NOW_MS + 1000, "{}", next - NOW_MS);
        assert!(
            !app.needs_frame(false),
            "a timer draws on a wake, not every frame"
        );
        // That wake redraws the running timer's card, not the pane.
        app.damage = Damage::Live;
        let live = app.take_damage().unwrap();
        let card = app.layout.timers.as_ref().unwrap().row(id).unwrap().rect;
        assert!(live.y <= card.y as i32 && live.y + live.height >= card.bottom() as i32);
        assert!((live.height as f32) < card.height * 1.5, "{live:?}");

        // Minimized, or in another section, nothing wakes it.
        app.update_watch(true);
        assert_eq!(deadline(&app), None);
        app.show_section(Section::Alarms);
        app.update_watch(false);
        assert_eq!(deadline(&app), None);
        app.show_section(Section::Timer);
        // Paused, it does not change.
        let at = timer_button(&app, id, true);
        click(&mut app, at);
        app.update_watch(false);
        assert_eq!(deadline(&app), None);
        // Run out, the last wake is its end; then nothing.
        let at = timer_button(&app, id, true);
        click(&mut app, at);
        advance(59_900);
        app.update_watch(false);
        assert_eq!(deadline(&app), Some(NOW_MS + 60_000));
        advance(100);
        app.update_watch(false);
        assert_eq!(deadline(&app), None);
        assert!(app.data.timers[0].is_finished(test_ms()));
        // The shell rang it: it goes back to its whole minute.
        app.runtime.timers_done.insert(id, NOW_MS + 60_000);
        app.settle_timers();
        assert_eq!(app.data.timers[0].state, TimerState::Idle);
    }

    #[test]
    fn the_stopwatchs_glass_buttons_ease_and_start_bounces_once_however_it_is_pressed() {
        let mut app = clock_app();
        app.show_section(Section::Stopwatch);
        settle(&mut app);
        let right = Hit::Stopwatch(StopwatchHit::Right);
        let mut now = Instant::now() + Duration::from_secs(10);
        app.step_motion(now);
        app.take_damage();
        assert!(!app.needs_frame(false), "a still window asks for nothing");

        // Under the pointer Start lights up, repainting only around itself, and comes to rest.
        let at = center(app.layout.stopwatch.as_ref().unwrap().right);
        app.pointer_moved(at.0, at.1, NO_MODS);
        let (frames, widest) = run_frames(&mut app, now);
        assert!(frames > 3, "the light eases in over a few frames: {frames}");
        assert!(
            widest < app.size.0 as i32 / 4,
            "only the button's neighbourhood repaints while it eases: {widest}px"
        );
        assert_eq!(app.buttons.motion(right).hover, 1.0);
        now += Duration::from_secs(10);

        // Clicked, Space on it, Space with nothing focused: each time it bounces, once.
        let mut peaks = Vec::new();
        for way in 0..3 {
            match way {
                0 => click(&mut app, at),
                1 => {
                    app.state.keyboard_focus = Some(right);
                    app.key(vk::SPACE, NO_MODS);
                }
                _ => {
                    app.state.keyboard_focus = None;
                    app.key(vk::SPACE, NO_MODS);
                }
            }
            assert_eq!(app.data.stopwatch.is_running(), way != 1);
            let mut peak = 0.0f32;
            for _ in 0..90 {
                now += Duration::from_millis(8);
                app.step_motion(now);
                peak = peak.max(app.buttons.motion(right).pop);
            }
            peaks.push(peak);
        }
        assert!(peaks[0] > 0.1, "it bounces: {peaks:?}");
        for peak in &peaks[1..] {
            assert!(
                (peak - peaks[0]).abs() < 0.02,
                "the same bounce every way, not two at once: {peaks:?}"
            );
        }

        // Stopped, the window is still again.
        app.key(vk::SPACE, NO_MODS);
        assert!(!app.data.stopwatch.is_running());
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn the_stopwatch_marks_laps_and_draws_only_while_it_runs_on_show() {
        let mut app = clock_app();
        app.show_section(Section::Stopwatch);
        settle(&mut app);
        assert!(!app.needs_frame(false));
        let watch = |app: &CalendarApp| app.layout.stopwatch.clone().unwrap();
        assert!(!watch(&app).left_enabled, "nothing to lap or reset at zero");

        app.key(vk::SPACE, NO_MODS);
        assert!(app.data.stopwatch.is_running());
        assert!(
            app.needs_frame(false),
            "running on show, it draws every frame"
        );
        assert!(!app.needs_frame(true), "minimized, it does not");
        // Each frame redraws the readout and the lap under way only.
        app.take_damage();
        app.step_motion(Instant::now());
        let live = app.take_damage().unwrap();
        let layout = watch(&app);
        assert_eq!(live, outer(layout.live_rect()));
        assert!((live.height as f32) < layout.laps.bottom() - layout.readout.y);

        advance(12_340);
        app.key(KEY_L, NO_MODS);
        advance(10_000);
        let at = center(watch(&app).left);
        click(&mut app, at);
        assert_eq!(app.data.stopwatch.laps, vec![12_340, 22_340]);
        assert_eq!(
            watch(&app).rows.len(),
            3,
            "the lap under way and two marked"
        );

        // Stopped, it draws no more once its button's springs are still; Start again runs on
        // from where it was.
        let at = center(watch(&app).right);
        click(&mut app, at);
        settle(&mut app);
        assert!(!app.needs_frame(false));
        advance(5_000);
        assert_eq!(app.data.stopwatch.elapsed_ms(test_ms()), 22_340);
        let at = center(watch(&app).right);
        click(&mut app, at);
        // Off screen it keeps counting, without drawing.
        app.show_section(Section::Timer);
        settle(&mut app);
        assert!(!app.needs_frame(false), "it keeps counting without drawing");
        advance(1_000);
        assert_eq!(app.data.stopwatch.elapsed_ms(test_ms()), 23_340);
        app.show_section(Section::Stopwatch);
        app.key(vk::SPACE, NO_MODS);
        // Delete resets it once stopped.
        app.key(vk::DELETE, NO_MODS);
        assert_eq!(app.data.stopwatch, Stopwatch::default());
        assert_eq!(app.state.keyboard_focus, None);
    }

    #[test]
    fn cities_are_added_by_search_once_and_taken_away() {
        let mut app = clock_app();
        app.show_section(Section::WorldClock);
        app.update_watch(false);
        assert!(!app.minute_ticks, "no city, no clock to move");

        // "+" opens the picker: typing finds, Enter adds the highlighted city.
        let at = center(app.layout.add);
        click(&mut app, at);
        assert!(app.picker.is_some());
        app.update_watch(false);
        assert!(app.minute_ticks, "the picker shows the cities' time");
        type_text(&mut app, "tóq");
        app.key(vk::ENTER, NO_MODS);
        assert!(app.picker.is_none());
        assert_eq!(app.data.world_clocks.len(), 1);
        let tokyo = app.data.world_clocks[0].clone();
        assert_eq!(
            (tokyo.city.as_str(), tokyo.zone.as_str()),
            ("Tokyo", "Tokyo Standard Time")
        );
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::World(WorldHit::Row(tokyo.id)))
        );

        // A click on a result adds it, and leaves no focus ring.
        app.key(KEY_N, CTRL);
        type_text(&mut app, "londres");
        let card = app.layout.world.as_ref().unwrap().picker.clone().unwrap();
        click(&mut app, center(card.row(0).unwrap()));
        assert_eq!(app.data.world_clocks.len(), 2);
        assert_eq!(app.data.world_clocks[1].city, "London");
        assert_eq!(app.state.keyboard_focus, None);
        // A city already on the clock is not added twice.
        app.key(KEY_N, CTRL);
        type_text(&mut app, "tokyo");
        app.key(vk::ENTER, NO_MODS);
        assert_eq!(app.data.world_clocks.len(), 2);
        // A click outside the picker, or Esc, puts it away.
        app.key(KEY_N, CTRL);
        let outside = (app.layout.pane.x + 4.0, app.layout.pane.bottom() - 4.0);
        click(&mut app, outside);
        assert!(app.picker.is_none());
        app.key(KEY_N, CTRL);
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.picker.is_none());

        // Delete takes away the city with the keyboard, which moves on to the next.
        app.key(vk::DOWN, NO_MODS);
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::World(WorldHit::Row(tokyo.id)))
        );
        app.key(vk::DELETE, NO_MODS);
        let london = app.data.world_clocks[0].id;
        assert_eq!(
            app.state.keyboard_focus,
            Some(Hit::World(WorldHit::Row(london)))
        );
        let remove = app
            .layout
            .world
            .as_ref()
            .unwrap()
            .row(london)
            .unwrap()
            .remove;
        click(&mut app, center(remove));
        assert!(app.data.world_clocks.is_empty());
        app.update_watch(false);
        assert!(!app.minute_ticks);
    }

    #[test]
    fn the_wheel_and_the_page_keys_scroll_a_clock_list_only_over_it() {
        let mut app = clock_app();
        for name in [
            "São Paulo",
            "Lisbon",
            "New York",
            "Los Angeles",
            "Tokyo",
            "Sydney",
            "New Delhi",
            "London",
            "Paris",
        ] {
            let city = find_city(name).unwrap();
            let id = app.data.new_id();
            app.data.world_clocks.push(WorldClock {
                id,
                city: city.name_en.into(),
                zone: city.zone.into(),
            });
        }
        app.show_section(Section::WorldClock);
        let max = app.layout.world.as_ref().unwrap().max_scroll;
        assert!(max > WHEEL_STEP, "{max}");
        // Over the sidebar the wheel does nothing; over the cities it scrolls them.
        app.wheel(20.0, 300.0, -1.0, false);
        assert_eq!(app.scrollers.world.target(), 0.0);
        assert!(!app.scrollers.world.is_animating());
        let area = app.layout.world.as_ref().unwrap().area;
        app.wheel(area.center_x(), area.center_y(), -1.0, false);
        assert_eq!(app.scrollers.world.target(), WHEEL_STEP);
        assert_eq!(app.scrollers.world.scrollbar_alpha, 1.0);
        assert!(app.needs_frame(false));
        settle(&mut app);
        assert!(!app.needs_frame(false));
        assert_eq!(app.scrollers.world.offset(), WHEEL_STEP);
        assert_eq!(app.scrollers.world.scrollbar_alpha, 0.0);
        app.key(vk::END, NO_MODS);
        assert_eq!(app.scrollers.world.target(), max);
        app.key(vk::PAGE_UP, NO_MODS);
        assert!(app.scrollers.world.target() < max);
        app.key(vk::HOME, NO_MODS);
        assert_eq!(app.scrollers.world.target(), 0.0);
    }

    #[test]
    fn live_damage_stays_live_with_the_pane_and_widens_with_anything_else() {
        let mut damage = Damage::Clean;
        damage.mark(Damage::Live);
        damage.mark(Damage::Live);
        assert_eq!(damage, Damage::Live);
        damage.mark(Damage::Pane);
        assert_eq!(damage, Damage::Pane);
        damage.mark(Damage::Live);
        assert_eq!(damage, Damage::Pane);
        damage.mark(Damage::Sidebar);
        assert_eq!(damage, Damage::Full);
        let mut lights = Damage::Lights;
        lights.mark(Damage::Live);
        assert_eq!(lights, Damage::Full);
    }

    /// A glass button in an open editor eases, and is pressed, by repainting only around
    /// the editor's card, and the frame those small repaints leave is the frame a whole
    /// repaint draws: no lag from repainting the pane, and nothing left behind.
    #[test]
    fn an_editors_buttons_repaint_only_their_card_and_match_a_whole_frame() {
        type Open = fn(&mut CalendarApp);
        type Pick = fn(&CalendarApp) -> Option<shell_ui::RectF>;
        let cases: [(Open, Pick, bool); 2] = [
            (
                |app| {
                    app.show_section(Section::Alarms);
                    app.new_alarm();
                },
                |app| {
                    let editor = app.layout.alarms.as_ref()?.editor.as_ref()?;
                    editor.field(AlarmField::Day(Weekday::Monday))
                },
                true,
            ),
            (
                |app| app.new_event_at(Date::new(2026, 12, 16).at(14, 0)),
                |app| app.layout.editor.as_ref()?.field(EditorField::Save),
                false,
            ),
        ];
        for (open, pick, click) in cases {
            let mut app = app_with(&[]);
            app.set_focused(true);
            open(&mut app);
            let start = Instant::now();
            run_frames(&mut app, start);
            let _ = app.take_damage();
            let (w, h, _) = app.size;
            let whole = ScreenRect::new(0, 0, w as i32, h as i32);
            app.render(whole, true);
            let card = app.open_card().expect("an editor is open");
            let (x, y) = center(pick(&app).expect("the button is laid out"));
            app.pointer_moved(x, y, NO_MODS);
            if click {
                app.pressed(x, y, NO_MODS, false);
                app.released(x, y);
            }
            let reach = inflate(card, 24.0 * app.layout.scale);
            let mut now = start + Duration::from_secs(5);
            let mut frames = 0;
            while app.needs_frame(false) {
                now += Duration::from_millis(8);
                app.step_motion(now);
                if let Some(rect) = app.take_damage() {
                    assert!(
                        rect.x as f32 >= reach.x
                            && rect.y as f32 >= reach.y
                            && (rect.x + rect.width) as f32 <= reach.x + reach.width
                            && (rect.y + rect.height) as f32 <= reach.y + reach.height,
                        "{rect:?} reaches past the card {card:?}"
                    );
                    app.render(rect, true);
                }
                frames += 1;
                assert!(frames < 400, "the buttons never came to rest");
            }
            assert!(frames > 1, "the button eased");
            let partial = app.frame.clone();
            app.render(whole, true);
            let stale = partial
                .iter()
                .zip(&app.frame)
                .filter(|&(a, b)| {
                    (0..4).any(|byte| {
                        let (a, b) = ((a >> (byte * 8)) & 0xFF, (b >> (byte * 8)) & 0xFF);
                        a.abs_diff(b) > 3
                    })
                })
                .count();
            assert_eq!(stale, 0, "pixels the small repaints left behind");
        }
    }

    /// Renders the Calendar offscreen to PNGs for visual review (no window is created):
    /// `MAKO_CALENDAR_SNAPSHOT_DIR=<dir> cargo test -p platform-windows calendar_snapshot -- --ignored`
    /// `MAKO_CALENDAR_SNAPSHOT_LANG=en-US` draws every one in that language.
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn calendar_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_CALENDAR_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        let only_lang = std::env::var("MAKO_CALENDAR_SNAPSHOT_LANG")
            .ok()
            .map(|tag| Language::from_locale_tag(&tag));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, interface, scale, size, shot) in [
            (
                "light-card-over-sidebar",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "over-calendar",
            ),
            (
                "dark-card-over-sidebar",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "over-calendar",
            ),
            (
                "light-alarm-over-sidebar",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "over-alarms",
            ),
            (
                "dark-picker-over-sidebar",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "over-world",
            ),
            (
                "light",
                shell_core::InterfaceTheme::Light,
                1.0f32,
                (1040u32, 700u32),
                "month",
            ),
            (
                "dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "month",
            ),
            (
                "light-editor",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "editor",
            ),
            (
                "dark-editor",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "editor",
            ),
            (
                "dark-editor-confirm-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                (1040, 700),
                "confirm",
            ),
            (
                "light-min-1.5x",
                shell_core::InterfaceTheme::Light,
                1.5,
                (880, 560),
                "month",
            ),
            (
                "light-slide-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                (1040, 700),
                "slide",
            ),
            (
                "dark-drag",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1200, 780),
                "drag",
            ),
            (
                "light-en-wide",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1500, 900),
                "english",
            ),
            (
                "light-week",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "week",
            ),
            (
                "dark-week-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                (1040, 700),
                "week",
            ),
            (
                "light-week-drag-1.5x",
                shell_core::InterfaceTheme::Light,
                1.5,
                (1040, 700),
                "week-drag",
            ),
            (
                "dark-week-new",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1200, 780),
                "week-new",
            ),
            (
                "light-day",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "day",
            ),
            (
                "dark-day-editor",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "day-editor",
            ),
            (
                "light-year",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "year",
            ),
            (
                "dark-year-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (880, 560),
                "year",
            ),
            (
                "light-zoom",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "zoom",
            ),
            (
                "light-alarms",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "alarms",
            ),
            (
                "dark-alarms",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "alarms",
            ),
            (
                "light-alarms-editor",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "alarms-editor",
            ),
            (
                "dark-alarms-editor-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (1040, 700),
                "alarms-editor",
            ),
            (
                "light-alarms-empty",
                shell_core::InterfaceTheme::Light,
                1.0,
                (880, 560),
                "alarms-empty",
            ),
            (
                "light-glass-press",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "glass-press",
            ),
            (
                "dark-glass-press-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                (1040, 700),
                "glass-press",
            ),
            (
                "light-pill-glide",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "pill-glide",
            ),
            (
                "dark-pill-glide-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (1040, 700),
                "pill-glide",
            ),
            (
                "light-today-press",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "today-press",
            ),
            (
                "light-select-glide",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "select-glide",
            ),
            (
                "dark-mini-turn-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                (1040, 700),
                "mini-turn",
            ),
            (
                "light-editor-pop",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "editor-pop",
            ),
            (
                "dark-alarm-pop-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (1040, 700),
                "alarm-pop",
            ),
            (
                "light-timer",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "timer",
            ),
            (
                "dark-timer-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (1040, 700),
                "timer",
            ),
            (
                "dark-timer-empty",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (880, 560),
                "timer-empty",
            ),
            (
                "light-stopwatch-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                (1040, 700),
                "stopwatch",
            ),
            (
                "dark-stopwatch",
                shell_core::InterfaceTheme::Dark,
                1.0,
                (1040, 700),
                "stopwatch",
            ),
            (
                "light-stopwatch-zero",
                shell_core::InterfaceTheme::Light,
                1.0,
                (880, 560),
                "stopwatch-zero",
            ),
            (
                "light-world",
                shell_core::InterfaceTheme::Light,
                1.0,
                (1040, 700),
                "world",
            ),
            (
                "dark-world-1.5x",
                shell_core::InterfaceTheme::Dark,
                1.5,
                (1040, 700),
                "world",
            ),
            (
                "dark-world-picker-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                (1040, 700),
                "world-picker",
            ),
            (
                "light-world-picker",
                shell_core::InterfaceTheme::Light,
                1.0,
                (880, 560),
                "world-picker",
            ),
            (
                "light-world-empty-en",
                shell_core::InterfaceTheme::Light,
                1.0,
                (880, 560),
                "world-empty",
            ),
        ] {
            let (w, h) = (
                (size.0 as f32 * scale).round() as u32,
                (size.1 as f32 * scale).round() as u32,
            );
            let mut data = CalendarData::default();
            data.ensure_calendars(&[
                ("Pessoal", 0xFF_0A84FF),
                ("Trabalho", 0xFF_AF52DE),
                ("Família", 0xFF_34C759),
            ]);
            let calendars: Vec<ItemId> =
                data.calendars.iter().map(|calendar| calendar.id).collect();
            let mut add = |title: &str, calendar: usize, day: u8, from: (u8, u8), minutes: i64| {
                let id = data.new_id();
                let start = Date::new(2026, 12, day).at(from.0, from.1);
                data.events.push(Event {
                    id,
                    calendar: calendars[calendar],
                    title: title.into(),
                    start,
                    end: start.add_minutes(minutes),
                    ..Event::default()
                });
                id
            };
            add("Academia", 0, 7, (7, 0), 60);
            let dentist = add("Dentista", 0, 7, (15, 30), 45);
            add("Revisão do sprint", 1, 7, (10, 0), 90);
            add("Café com o time", 2, 7, (10, 30), 30);
            add("Pilates", 0, 9, (8, 0), 60);
            add("Reunião de planejamento", 1, 10, (13, 0), 120);
            let duty = add("Plantão", 1, 10, (0, 0), 2 * 24 * 60);
            add("Jantar com a Ana", 2, 7, (20, 0), 120);
            let delivery = add("Entrega do projeto", 1, 11, (18, 0), 30);
            add("Aniversário do Léo", 2, 19, (12, 0), 180);
            let trip = add("Viagem a Floripa", 2, 24, (0, 0), 4 * 24 * 60);
            let fair = add("Feira de tecnologia", 1, 2, (0, 0), 3 * 24 * 60);
            let weekly = add("Aula de inglês", 0, 1, (19, 0), 60);
            for id in [trip, fair, duty] {
                data.event_mut(id).unwrap().all_day = true;
            }
            data.event_mut(weekly).unwrap().repeat = Repeat::every(RepeatUnit::Week);
            data.event_mut(dentist).unwrap().location = "Clínica Sorriso".into();
            if shot == "month" && scale == 1.5 {
                data.calendars[2].visible = false;
            }
            let lang = match &only_lang {
                Some(lang) => *lang,
                None if matches!(shot, "english" | "world-empty") => Language::EnUs,
                None => Language::PtBr,
            };
            data.translate_default_calendars(lang);
            let mut app = CalendarApp::new(
                data,
                None,
                Appearance {
                    interface,
                    accent: if shot == "english" {
                        shell_core::AccentColor::Purple
                    } else {
                        shell_core::AccentColor::default()
                    },
                    ..Appearance::default()
                },
                false,
                (lang, shot != "english"),
                (w, h, scale),
                fixed_clock,
                &Win32FontSource.load_ui_fonts(),
            );
            app.set_focused(true);
            app.sidebar.snap(&app.layout);
            set_now(NOW_MS);
            app.now_ms = test_ms;
            app.zones = snapshot_zones;
            let show = |app: &mut CalendarApp, section: Section| {
                app.show_section(section);
                app.sidebar.snap(&app.layout);
                app.state.sidebar = app.sidebar.motion();
            };
            match shot {
                "timer" | "timer-empty" => {
                    if shot == "timer" {
                        for (label, minutes, state) in [
                            (
                                "Chá",
                                5,
                                TimerState::Running {
                                    ends_at_ms: NOW_MS + 192_000,
                                },
                            ),
                            (
                                "Pão no forno",
                                45,
                                TimerState::Paused {
                                    remaining_ms: 31 * 60_000 + 5_000,
                                },
                            ),
                            (
                                "",
                                10,
                                TimerState::Running {
                                    ends_at_ms: NOW_MS - 5_000,
                                },
                            ),
                            ("Ovos cozidos", 9, TimerState::Idle),
                        ] {
                            let id = app.data.new_id();
                            app.data.timers.push(Timer {
                                id,
                                label: label.into(),
                                duration_ms: minutes * 60_000,
                                state,
                                sound: 1,
                            });
                        }
                    }
                    show(&mut app, Section::Timer);
                    if scale > 1.0 {
                        app.focus_composer();
                    } else {
                        let preset = app.layout.timers.as_ref().unwrap().composer.presets[2];
                        app.pointer_moved(preset.center_x(), preset.center_y(), NO_MODS);
                    }
                }
                "stopwatch" | "stopwatch-zero" => {
                    if shot == "stopwatch" {
                        app.data.stopwatch = Stopwatch {
                            state: StopwatchState::Running {
                                started_ms: NOW_MS - 83_450,
                                carried_ms: 0,
                            },
                            laps: vec![21_300, 40_120, 62_870],
                        };
                    }
                    show(&mut app, Section::Stopwatch);
                    if shot == "stopwatch" && scale == 1.0 {
                        app.key(vk::TAB, NO_MODS);
                    }
                }
                "world" | "world-picker" | "world-empty" => {
                    if shot != "world-empty" {
                        for name in [
                            "São Paulo",
                            "Lisbon",
                            "New York",
                            "Los Angeles",
                            "Tokyo",
                            "Sydney",
                            "New Delhi",
                        ] {
                            let city = find_city(name).unwrap();
                            let id = app.data.new_id();
                            app.data
                                .world_clocks
                                .push(shell_core::calendar::WorldClock {
                                    id,
                                    city: city.name_en.into(),
                                    zone: city.zone.into(),
                                });
                        }
                    }
                    show(&mut app, Section::WorldClock);
                    if shot == "world-picker" {
                        app.open_picker();
                        type_text(&mut app, "sa");
                        app.key(vk::DOWN, NO_MODS);
                        app.key(vk::DOWN, NO_MODS);
                    } else if let Some(row) = app.layout.world.as_ref().unwrap().rows.get(1) {
                        // Larger, the pointer is on the city's glass "x", turned red.
                        let at = center(if scale > 1.0 { row.remove } else { row.rect });
                        app.pointer_moved(at.0, at.1, NO_MODS);
                    }
                }
                "editor" | "confirm" => {
                    let day = Date::new(2026, 12, 16);
                    if shot == "confirm" {
                        app.open_event(weekly, Date::new(2026, 12, 15).at(19, 0), day.add_days(-1));
                        app.with_editor(|editor, _| editor.activate(EditorField::Delete));
                    } else {
                        app.new_event_at(day.at(14, 0));
                        type_text(&mut app, "Café com o time");
                        app.with_editor(|editor, _| {
                            editor.focus_on(EditorField::Location);
                            EditorOutcome::Redraw
                        });
                        type_text(&mut app, "Padaria da esquina");
                    }
                }
                "slide" => {
                    app.show_period(Date::new(2027, 1, 1));
                    if let Some(slide) = &mut app.slide {
                        slide.progress = 0.38;
                    }
                }
                "drag" => {
                    let chip = app
                        .layout
                        .chips
                        .iter()
                        .find(|chip| chip.chip.event == delivery)
                        .map(|chip| center(chip.rect))
                        .unwrap();
                    let to = center(app.layout.cell(Date::new(2026, 12, 9)).unwrap());
                    app.pressed(chip.0, chip.1, NO_MODS, false);
                    app.pointer_moved(to.0 + 14.0, to.1 + 6.0, NO_MODS);
                }
                "english" => {
                    app.select(Date::new(2026, 12, 24));
                    app.slide = None;
                    app.key(vk::TAB, NO_MODS);
                    let row = center(app.layout.agenda_rows[0].rect);
                    app.pointer_moved(row.0, row.1, NO_MODS);
                }
                "week" | "week-drag" | "week-new" => {
                    app.key(KEY_1 + 1, CTRL);
                    let timeline = app.layout.timeline.as_ref().unwrap();
                    let block = timeline
                        .block(dentist, Date::new(2026, 12, 7).at(15, 30))
                        .unwrap();
                    match shot {
                        "week" => {
                            let at = (block.center_x(), block.y + 6.0 * scale);
                            app.pointer_moved(at.0, at.1, NO_MODS);
                        }
                        "week-drag" => {
                            let from = (block.center_x(), block.y + 8.0 * scale);
                            let to = timeline.column(Date::new(2026, 12, 9)).unwrap();
                            let y = from.1 - 2.2 * timeline::HOUR_H * scale;
                            app.pressed(from.0, from.1, NO_MODS, false);
                            app.pointer_moved(to.center_x(), y, NO_MODS);
                        }
                        _ => app.new_event_at(Date::new(2026, 12, 11).at(9, 0)),
                    }
                }
                "day" => {
                    app.key(KEY_1, CTRL);
                }
                "day-editor" => {
                    app.key(KEY_1, CTRL);
                    app.open_event(
                        dentist,
                        Date::new(2026, 12, 7).at(15, 30),
                        Date::new(2026, 12, 7),
                    );
                }
                "year" => {
                    app.key(KEY_1 + 3, CTRL);
                    let day = app
                        .layout
                        .year
                        .as_ref()
                        .unwrap()
                        .day(Date::new(2026, 6, 17))
                        .unwrap();
                    app.pointer_moved(day.center_x(), day.center_y(), NO_MODS);
                }
                "zoom" => {
                    app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
                    app.key(KEY_1 + 1, CTRL);
                    if let Some(zoom) = &mut app.zoom {
                        zoom.progress = 0.3;
                    }
                }
                "alarms" | "alarms-editor" | "alarms-empty" | "glass-press" | "alarm-pop" => {
                    let mut ids = Vec::new();
                    if shot != "alarms-empty" {
                        let mon_wed_fri = WeekdaySet::EMPTY
                            .toggled(Weekday::Monday)
                            .toggled(Weekday::Wednesday)
                            .toggled(Weekday::Friday);
                        for (label, time, days, enabled) in [
                            ("Acordar", (6, 45), WeekdaySet::WEEKDAYS, true),
                            ("", (8, 30), WeekdaySet::WEEKENDS, true),
                            ("Academia", (18, 0), mon_wed_fri, false),
                            ("Remédio", (9, 15), WeekdaySet::EMPTY, true),
                            (
                                "Reunião com o time de produto",
                                (14, 0),
                                WeekdaySet::EMPTY,
                                true,
                            ),
                        ] {
                            ids.push(add_alarm(&mut app, label, time, days, enabled));
                        }
                        // The one-time "Remédio" rang this morning; "Acordar" is snoozed.
                        app.runtime.alarm_fired.insert(ids[3], TODAY.at(9, 15));
                        app.runtime.snoozed.insert(ids[0], 0);
                    }
                    app.show_section(Section::Alarms);
                    app.sidebar.snap(&app.layout);
                    app.state.sidebar = app.sidebar.motion();
                    if shot == "alarm-pop" {
                        // Growing out of its alarm's card, a little past halfway.
                        app.open_alarm(ids[1]);
                        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
                        if let Some(pop) = &mut app.card_pop {
                            pop.progress = 0.45;
                            pop.velocity = 4.0;
                        }
                    } else if shot == "glass-press" {
                        // Save held down, and Tuesday bouncing as it was just turned on.
                        app.open_alarm(ids[2]);
                        let card = app.layout.alarms.as_ref().unwrap().editor.clone().unwrap();
                        let day = Hit::Alarm(AlarmHit::Field(AlarmField::Day(Weekday::Tuesday)));
                        app.activate(day);
                        let save = center(card.field(AlarmField::Save).unwrap());
                        app.pointer_moved(save.0, save.1, NO_MODS);
                        app.pressed(save.0, save.1, NO_MODS, false);
                        settle_buttons(&mut app);
                        app.buttons.kick(day);
                        step_buttons_for(&mut app, 5);
                    } else if shot == "alarms-editor" {
                        app.open_alarm(ids[2]);
                        let card = app.layout.alarms.as_ref().unwrap().editor.clone().unwrap();
                        app.with_alarm_editor(|editor, _| {
                            editor.focus_on(AlarmField::Label);
                            EditorOutcome::Redraw
                        });
                        let sound = card.field(AlarmField::Sound).unwrap();
                        app.pointer_moved(sound.right() - 6.0, sound.center_y(), NO_MODS);
                    } else if let Some(row) = app.layout.alarms.as_ref().unwrap().rows.get(1) {
                        let at = center(row.rect);
                        app.pointer_moved(at.0, at.1, NO_MODS);
                    }
                }
                "pill-glide" => {
                    // Pressed on "Week", the pill turns liquid; let go, it glides there.
                    settle_buttons(&mut app);
                    let week = center(app.layout.rect_of(Hit::View(CalendarView::Week)).unwrap());
                    app.pointer_moved(week.0, week.1, NO_MODS);
                    app.pressed(week.0, week.1, NO_MODS, false);
                    step_buttons_for(&mut app, 4);
                    app.released(week.0, week.1);
                    app.zoom = None;
                    step_buttons_for(&mut app, 9);
                }
                "select-glide" | "mini-turn" => {
                    // A week later: the tile glides down and the agenda crossfades; or the small
                    // month turns, its days drifting away as they fade.
                    app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
                    app.step_motion(Instant::now());
                    if shot == "select-glide" {
                        app.key(vk::DOWN, NO_MODS);
                    } else {
                        app.turn_mini(1);
                    }
                    let start = Instant::now();
                    for frame in 1..=5 {
                        app.step_motion(start + Duration::from_millis(8 * frame));
                    }
                }
                "editor-pop" => {
                    app.new_event_at(Date::new(2026, 12, 16).at(14, 0));
                    app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
                    if let Some(pop) = &mut app.card_pop {
                        pop.progress = 0.5;
                        pop.velocity = 4.0;
                    }
                }
                // A card carried over the sidebar.
                "over-calendar" | "over-alarms" | "over-world" => {
                    let at = ["over-calendar", "over-alarms", "over-world"]
                        .iter()
                        .position(|name| *name == shot)
                        .unwrap();
                    let (section, open) = CARDS[at];
                    app.show_section(section);
                    open(&mut app);
                    app.card_at = Some((70.0, 120.0));
                    app.update_layout();
                }
                "today-press" => {
                    let today = center(app.layout.today);
                    app.pointer_moved(today.0, today.1, NO_MODS);
                    app.pressed(today.0, today.1, NO_MODS, false);
                }
                _ => {
                    let cell = center(app.layout.cell(Date::new(2026, 12, 11)).unwrap());
                    app.pointer_moved(cell.0, cell.1 + 20.0 * scale, NO_MODS);
                }
            }
            if !matches!(shot, "glass-press" | "pill-glide") {
                settle_buttons(&mut app);
            }
            if !matches!(shot, "editor-pop" | "alarm-pop") {
                // The editors' cards as they are once open.
                app.card_pop = None;
            }
            app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
            let dark = interface == shell_core::InterfaceTheme::Dark;
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let px = app.frame[(y * w + x) as usize];
                    let a = (px >> 24) as f32 / 255.0;
                    // Stand-in for the blurred desktop seen through the host backdrop.
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    let base: f32 = if dark { 34.0 } else { 226.0 };
                    let bg = [base + 30.0 * u, base + 10.0 * v, base + 30.0 * (1.0 - u)];
                    for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                        let c = ((px >> shift) & 0xFF) as f32 + bg[i].min(255.0) * (1.0 - a);
                        rgb.push(c.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
            std::fs::write(
                dir.join(format!("calendar-{name}.png")),
                crate::test_png::encode_png(w, h, &rgb),
            )
            .unwrap();
        }
    }

    #[test]
    fn ecosystem_ipc_mutations_update_calendar_state_without_stealing_focus() {
        let mut app = app_with(&[]);
        app.now_ms = || 10_000_000;
        assert_eq!(app.section, Section::Calendar);

        // Background mutations must NOT request window focus or switch the user's section.
        assert!(!app.apply_ipc_message(CalendarMessage::StartTimer {
            duration_ms: 300_000,
            label: "Tea".into(),
        }));
        assert_eq!(app.section, Section::Calendar);
        assert_eq!(app.data.timers.len(), 1);
        let timer_id = app.data.timers[0].id;

        assert!(!app.apply_ipc_message(CalendarMessage::AddTimerTime {
            timer: timer_id,
            extra_ms: 60_000,
        }));
        assert!(!app.apply_ipc_message(CalendarMessage::PauseTimer { timer: timer_id }));
        assert_eq!(
            app.data.timer(timer_id).unwrap().remaining_ms(10_000_000),
            360_000
        );
        assert!(!app.apply_ipc_message(CalendarMessage::ResumeTimer { timer: timer_id }));
        assert!(!app.apply_ipc_message(CalendarMessage::ResetTimer { timer: timer_id }));
        assert!(!app.apply_ipc_message(CalendarMessage::RemoveTimer { timer: timer_id }));
        assert!(app.data.timers.is_empty());

        assert!(!app.apply_ipc_message(CalendarMessage::CreateAlarm {
            time: TimeOfDay::new(6, 45),
            label: "Run".into(),
        }));
        assert_eq!(app.data.alarms.len(), 1);

        assert!(!app.apply_ipc_message(CalendarMessage::CreateEvent {
            title: "Sync".into(),
            start: TODAY.at(14, 0),
            duration_minutes: 30,
        }));
        assert!(app.agenda.iter().any(|o| {
            app.data
                .event(o.event)
                .is_some_and(|ev| ev.title == "Sync")
        }));

        // Explicit navigation messages DO request focus.
        assert!(app.apply_ipc_message(CalendarMessage::ShowSection {
            section: Section::Timer,
        }));
        assert_eq!(app.section, Section::Timer);
    }

    #[test]
    fn alarms_page_keys_scroll_and_overlay_scrollbars_render_cleanly() {
        let mut app = app_with(&[]);
        for hour in 5..15u8 {
            add_alarm(&mut app, "Alarme", (hour, 0), WeekdaySet::WEEKDAYS, true);
        }
        show_alarms(&mut app);
        settle(&mut app);
        let max = app.layout.alarms.as_ref().unwrap().max_scroll;
        assert!(max > alarms::ROW_H, "{max}");

        // Wheel over the sidebar does not scroll the alarms list.
        app.wheel(20.0, 200.0, -1.0, false);
        assert_eq!(app.scrollers.alarms.target(), 0.0);

        app.key(vk::PAGE_DOWN, NO_MODS);
        assert!(app.scrollers.alarms.target() > 0.0);
        assert_eq!(app.scrollers.alarms.scrollbar_alpha, 1.0);
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);

        app.key(vk::END, NO_MODS);
        assert_eq!(app.scrollers.alarms.target(), max);
        app.key(vk::PAGE_UP, NO_MODS);
        assert!(app.scrollers.alarms.target() < max);
        app.key(vk::HOME, NO_MODS);
        assert_eq!(app.scrollers.alarms.target(), 0.0);
        settle(&mut app);
        assert_eq!(app.scrollers.alarms.scrollbar_alpha, 0.0);
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn popup_lists_support_calendar_dots_custom_alerts_type_ahead_and_cancel() {
        let mut app = app_with(&[("Consulta", TODAY, 14)]);
        app.data.events[0].reminders = vec![42];
        app.refresh();
        let event_id = app.data.events[0].id;
        let second_cal = app.data.calendars[1].id;
        app.open_event(event_id, TODAY.at(14, 0), TODAY);
        app.card_pop = None;

        // Custom reminder (42 min) stays visible in the dynamic Alert PopupList alongside presets.
        let alert_btn = app.layout.editor.as_ref().unwrap().field(EditorField::Alert).unwrap();
        let (items, checked) = scene::popup_items(
            CalendarPopup::Alert,
            &app.data,
            app.editor.as_ref().map(|open| &open.editor),
            None,
            app.strings,
        )
        .unwrap();
        assert_eq!(checked, Some(items.len() - 1));
        assert_eq!(items.last().unwrap().label.as_ref(), "42 min");

        // Open Alert via click, cancel with Escape leaving reminder unchanged.
        click(&mut app, center(alert_btn));
        assert!(app.popup_is_open());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(!app.popup_is_open());
        assert_eq!(app.editor.as_ref().unwrap().editor.alert, Some(42));

        // Calendar PopupList exposes color dots for every calendar and switches on Enter.
        let (cal_items, cal_checked) = scene::popup_items(
            CalendarPopup::Calendar,
            &app.data,
            app.editor.as_ref().map(|open| &open.editor),
            None,
            app.strings,
        )
        .unwrap();
        assert_eq!(cal_checked, Some(0));
        assert_eq!(cal_items.len(), app.data.calendars.len());
        assert!(cal_items.iter().all(|item| item.dot.is_some()));

        let cal_btn = app
            .layout
            .editor
            .as_ref()
            .unwrap()
            .field(EditorField::Calendar)
            .unwrap();
        click(&mut app, center(cal_btn));
        assert!(app.popup_is_open());
        app.key(vk::DOWN, NO_MODS);
        app.key(vk::ENTER, NO_MODS);
        assert_eq!(app.editor.as_ref().unwrap().editor.calendar, second_cal);

        // Type-ahead jumps to matching Repeat entry.
        let repeat_btn = app
            .layout
            .editor
            .as_ref()
            .unwrap()
            .field(EditorField::Repeat)
            .unwrap();
        click(&mut app, center(repeat_btn));
        app.typed('t'); // "Todo dia" in pt-BR
        app.key(vk::ENTER, NO_MODS);
        assert_eq!(app.editor.as_ref().unwrap().editor.repeat, RepeatUnit::Day);
    }

    #[test]
    fn city_picker_search_clear_button_resets_query_and_scroll() {
        let mut app = clock_app();
        app.show_section(Section::WorldClock);
        settle(&mut app);
        app.open_picker();
        let (w, h, _) = app.size;
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        settle(&mut app);
        assert!(app.card_pop.is_none());

        assert!(
            app.layout
                .world
                .as_ref()
                .unwrap()
                .picker
                .as_ref()
                .unwrap()
                .search_clear
                .is_none()
        );
        type_text(&mut app, "a");
        let list = app
            .layout
            .world
            .as_ref()
            .unwrap()
            .picker
            .as_ref()
            .unwrap()
            .list;
        app.wheel(list.center_x(), list.center_y(), -2.0, false);
        assert!(app.scrollers.picker.target() > 0.0);
        let clear = app
            .layout
            .world
            .as_ref()
            .unwrap()
            .picker
            .as_ref()
            .unwrap()
            .search_clear
            .expect("clear button visible with query");
        click(&mut app, center(clear));
        let picker = app.picker.as_ref().unwrap();
        assert!(picker.query.is_empty());
        assert_eq!(picker.scroll, 0.0);
        assert_eq!(app.scrollers.picker.offset(), 0.0);
        assert!(
            app.layout
                .world
                .as_ref()
                .unwrap()
                .picker
                .as_ref()
                .unwrap()
                .search_clear
                .is_none()
        );

        // Closing via Escape animates CardPop and settles to 0% idle.
        app.render(ScreenRect::new(0, 0, w as i32, h as i32), true);
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.card_pop.is_some());
        settle(&mut app);
        assert!(app.card_pop.is_none());
        assert!(!app.needs_frame(false));
    }

    #[test]
    fn reduce_motion_snaps_calendar_springs_scrollers_popups_and_cards_to_idle() {
        let mut app = clock_app();
        for name in [
            "São Paulo",
            "Lisbon",
            "New York",
            "Los Angeles",
            "Tokyo",
            "Sydney",
            "New Delhi",
            "London",
            "Paris",
        ] {
            let city = find_city(name).unwrap();
            let id = app.data.new_id();
            app.data.world_clocks.push(WorldClock {
                id,
                city: city.name_en.into(),
                zone: city.zone.into(),
            });
        }
        // Enable reduce_motion live via set_appearance.
        app.set_appearance(Appearance {
            reduce_motion: true,
            ..app.state.appearance
        });

        // View switch has no zoom/slide and snaps the pill.
        app.key(KEY_1 + 1, CTRL);
        assert!(app.zoom.is_none());
        assert!(app.slide.is_none());
        app.step_motion(Instant::now());
        let week = app.layout.rect_of(Hit::View(CalendarView::Week)).unwrap();
        assert_eq!(app.pill.motion().unwrap().center, week.center_x());
        assert!(!app.pill.is_moving());

        // Day selection has no fade, selection glide, or mini slide.
        app.select(TODAY.add_days(35));
        assert!(app.fades.is_empty());
        assert!(app.mini_slide.is_none());
        assert!(!app.selection.is_moving());

        // Editor and PopupList open/close immediately with no CardPop or fade frames.
        app.new_event(TODAY);
        assert!(app.card_pop.is_none());
        let repeat = app
            .layout
            .editor
            .as_ref()
            .unwrap()
            .field(EditorField::Repeat)
            .unwrap();
        click(&mut app, center(repeat));
        assert_eq!(app.popup.as_ref().unwrap().shown(), 1.0);
        assert!(!app.popup.as_ref().unwrap().is_moving());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(!app.popup_is_open());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.editor.is_none());
        assert!(app.card_pop.is_none());

        // Scroll in WorldClock snaps offset immediately to target (only scrollbar fade runs).
        app.show_section(Section::WorldClock);
        assert!(app.fades.is_empty());
        let area = app.layout.world.as_ref().unwrap().area;
        app.wheel(area.center_x(), area.center_y(), -1.0, false);
        assert_eq!(app.scrollers.world.offset(), WHEEL_STEP);
        assert_eq!(app.scrollers.world.target(), WHEEL_STEP);

        // Alarms editor & CityPicker open/close without CardPop.
        app.show_section(Section::Alarms);
        app.new_alarm();
        assert!(app.card_pop.is_none());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.card_pop.is_none());

        app.show_section(Section::WorldClock);
        app.open_picker();
        assert!(app.card_pop.is_none());
        app.key(vk::ESCAPE, NO_MODS);
        assert!(app.card_pop.is_none());
        settle(&mut app);
        assert!(!app.needs_frame(false));
    }
    #[test]
    fn the_menu_bar_says_what_can_be_done_and_does_it() {
        use crate::app_menus::testing::{assert_sound, can, command, is_on};

        let mut app = app_with(&[]);
        let s = app.strings;
        for (section, label) in Section::ALL.into_iter().zip(s.sections) {
            let menus = app.app_menus();
            assert_sound(&menus);
            let show = command(&menus, label);
            app.run_menu_action(app.menu_actions.get(show).unwrap());
            assert!(app.section == section);
            let menus = app.app_menus();
            assert_sound(&menus);
            assert!(is_on(&menus, label));
            assert_eq!(can(&menus, s.today), section == Section::Calendar);
        }
        app.show_section(Section::Calendar);
        app.key(KEY_1 + 1, CTRL);
        assert!(is_on(&app.app_menus(), s.views[1]));

        let menus = app.app_menus();
        let hidden = command(&menus, "Trabalho");
        app.run_menu_action(app.menu_actions.get(hidden).unwrap());
        assert!(!is_on(&app.app_menus(), "Trabalho"));

        // An open editor has the keyboard: only its text can be edited.
        app.key(KEY_N, CTRL);
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(!can(&menus, s.new_event) && can(&menus, shell_core::ui_strings(app.lang).paste));
    }
}
