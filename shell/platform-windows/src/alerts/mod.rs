//! The shell's alarm clock: it rings alarms, timers and the alerts of events whether the
//! Calendar app is open or not.
//!
//! A thread of its own (started by the main Dock) reads what the app saved, works out the
//! single next thing due and sleeps on one timer until exactly then: nothing runs in between.
//! It looks again when the app says its data changed, when the system clock or time zone
//! changes, when the computer wakes, and at least once an hour (a daylight saving change).
//!
//! What comes due shows as a Liquid Glass banner at the top right of the main display, carved
//! from the Dock's own glass (its shader, refracting the live desktop from the Dock's capture)
//! or, where that capture cannot be shared, over the system's blur. A banner never takes the
//! focus or the keyboard from the app in use; it grows out of a drop, stacks up to three, and
//! rings with the system's alarm sounds until answered. Only this thread writes
//! `calendar-runtime.json`; it never writes the app's `calendar.json`.

mod banner;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mako_ui::{Canvas, TextEngine};
use shell_core::calendar::alerts::{MAX_AUTO_SNOOZES, MAX_BANNERS, RING_FOR_MS, due_instant};
use shell_core::calendar::schedule::{self, advance, mark_handled, prune};
use shell_core::calendar::{
    Alert, AlertAction, AlertKind, AlertSound, AlertWords, CalendarData, Date, DateTime, Now,
    Runtime, alert_for, calendar_strings, due_now, next_due, store,
};
use shell_core::{AccentColor, Appearance, DockTheme, ScreenRect, ui_strings};
use shell_ipc::{CalendarMessage, default_calendar_pipe_name, send_calendar_message};
use shell_ports::FontSourcePort;
use shell_ui::{MENU_BAR_HEIGHT_DIP, RectF};
use windows::Win32::Foundation::{FILETIME, HANDLE, HWND, LPARAM, LRESULT, SYSTEMTIME, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_LOOP};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, IDC_ARROW,
    KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT, RegisterClassExW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetTimer, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, TranslateMessage, WDA_NONE, WM_APP, WM_DISPLAYCHANGE, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_POWERBROADCAST, WM_QUIT, WM_SETTINGCHANGE,
    WM_TIMECHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};

use self::banner::{
    BannerLayout, BannerLook, Glide, Part, Pointer, Slide, paint_mask, paint_overlay, slot_top,
};
use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::finder_fonts::Win32FontSource;
use crate::glass_menu::gpu::{GlassText, MenuMaterial, MenuShader};
use crate::glass_menu::{HighResTimer, compute_fade_morph_frame, primary_refresh_period};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{LocalClockNow, query_dnd_enabled};
use crate::{
    default_calendar_data_path, default_dock_config_path, primary_monitor_metrics,
    system_prefers_24h_clock, system_ui_language,
};

/// The longest the service sleeps without looking: a daylight saving change sends no message.
const MAX_SLEEP_MS: u64 = 60 * 60_000;
/// Wakes a little after the due instant, so the minute it rings on has begun.
const WAKE_MARGIN_MS: u64 = 30;
/// The frosted glass of a banner over the system's blur: blurrier than a menu, so the words
/// read over anything.
const BANNER_BLUR: f32 = 8.0;

const SCHEDULE_TIMER: usize = 1;
const DEADLINE_TIMER: usize = 2;
/// Posted to the service window when a command waits in the channel.
const WM_ALERT_COMMAND: u32 = WM_APP + 41;
/// `PBT_APMRESUMESUSPEND` and `PBT_APMRESUMEAUTOMATIC`: the computer woke.
const PBT_RESUMED: [usize; 2] = [0x7, 0x12];
/// `SPI_SETWORKAREA`: a bar or a taskbar took or gave back screen space.
const SPI_SETWORKAREA: usize = 0x2F;

/// `WM_MOUSELEAVE` (winuser.h), which the `windows` crate keeps in a feature this crate omits.
const WM_MOUSELEAVE: u32 = 0x02A3;

const WAKE_CHECK: u32 = 1;
const WAKE_DEADLINE: u32 = 2;
const WAKE_PLACE: u32 = 4;

/// What the banners look like, as the Dock is dressed.
#[derive(Debug, Clone)]
pub struct AlertLook {
    pub appearance: Appearance,
    pub theme: DockTheme,
}

enum Command {
    Reload,
    Look(Box<AlertLook>),
    Quit,
}

/// The running service; dropping it stops the thread, its banners and any sound.
pub struct AlertService {
    commands: Sender<Command>,
    /// The service window, as a raw handle (handles do not cross threads as `HWND`).
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl AlertService {
    /// Starts the service thread; `None` when it could not make its window. `capture` is the
    /// Dock's live view of the desktop, which its banners' glass refracts as the Dock's does.
    pub fn start(look: AlertLook, capture: Option<CaptureSource>) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-alerts".into())
            .spawn(move || run(inbox, look, capture, ready_tx))
            .ok()?;
        let window = ready.recv().ok().filter(|&raw| raw != 0)?;
        Some(Self {
            commands,
            window,
            thread: Some(thread),
        })
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            // SAFETY: Posts to the service's own window; a gone window fails harmlessly.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut c_void)),
                    WM_ALERT_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    /// The Calendar saved its data: read it again and re-arm.
    pub fn reload(&self) {
        self.send(Command::Reload);
    }

    /// Theme, accent, glass, language or clock changed.
    pub fn set_look(&self, look: AlertLook) {
        self.send(Command::Look(Box::new(look)));
    }
}

impl Drop for AlertService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            crate::msg_wait::join_answering_messages(
                thread,
                Instant::now() + Duration::from_secs(2),
            );
        }
    }
}

// ---- The clock -------------------------------------------------------------------------------

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// What time it is, on the wall clock (to the minute) and as an instant.
fn clock_now() -> Now {
    let local = LocalClockNow::now();
    Now {
        local: Date::new(local.year, local.month, local.day).at(local.hour, local.minute),
        unix_ms: unix_ms_now(),
    }
}

/// The instant a minute of the local wall clock happens, by the system's time zone and its
/// daylight saving rules for that day.
fn local_to_unix_ms(at: DateTime) -> u64 {
    let local = SYSTEMTIME {
        wYear: at.date.year.clamp(1601, 30_827) as u16,
        wMonth: u16::from(at.date.month),
        wDay: u16::from(at.date.day),
        wHour: u16::from(at.time.hour),
        wMinute: u16::from(at.time.minute),
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut file = FILETIME::default();
    // SAFETY: Plain value structs owned by this frame.
    let converted = unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).is_ok()
            && SystemTimeToFileTime(&utc, &mut file).is_ok()
    };
    if !converted {
        // Off by an hour at worst around a daylight saving change; the hourly look fixes it.
        let now = clock_now();
        let minutes = now.local.minutes_until(at);
        return now.unix_ms.saturating_add_signed(minutes * 60_000);
    }
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    // 100 ns ticks since 1601 to milliseconds since 1970.
    (ticks / 10_000).saturating_sub(11_644_473_600_000)
}

// ---- Sound -----------------------------------------------------------------------------------

fn media_file(name: &str) -> HSTRING {
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    HSTRING::from(PathBuf::from(windows).join("Media").join(name).as_os_str())
}

/// Plays `sound` in the background: a ring over and over, a chime once.
fn play(sound: AlertSound, looped: bool) {
    let file = match sound {
        AlertSound::Silent => return,
        AlertSound::Chime => media_file("Windows Notify Calendar.wav"),
        AlertSound::Ring(n) => media_file(&shell_core::calendar::alerts::alarm_sound_file(n)),
    };
    let mut flags = SND_FILENAME | SND_ASYNC;
    if looped {
        flags |= SND_LOOP;
    }
    // SAFETY: A file path the call copies; asynchronous, so it returns at once. A missing
    // file plays the system's default sound instead.
    let _ = unsafe { PlaySoundW(&file, None, flags) };
}

/// Plays alarm sound `n` once, as the Calendar app's editor chooses it.
pub(crate) fn preview(n: u8) {
    play(AlertSound::Ring(n), false);
}

/// Stops whatever sound this process plays.
pub(crate) fn hush() {
    // SAFETY: A null sound stops whatever this process plays.
    let _ = unsafe { PlaySoundW(PCWSTR::null(), None, SND_ASYNC) };
}

// ---- The service thread ----------------------------------------------------------------------

/// What a banner's window got: the pointer, or a new view of the desktop behind it.
#[derive(Debug, Clone, Copy)]
enum Input {
    Move(f32, f32),
    Down(f32, f32),
    Up(f32, f32),
    Leave,
    Backdrop,
}

thread_local! {
    /// Pointer input for the banners, by window, taken by the loop after each dispatch.
    static INBOX: RefCell<Vec<(isize, Input)>> = const { RefCell::new(Vec::new()) };
    /// What the service window was told (`WAKE_*`), taken by the loop.
    static WAKE: Cell<u32> = const { Cell::new(0) };
    /// The banner the pointer is tracked over (for its leave).
    static TRACKING: Cell<isize> = const { Cell::new(0) };
}

fn wake(flag: u32) {
    WAKE.with(|wake| wake.set(wake.get() | flag));
}

fn point(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16;
    (f32::from(x), f32::from(y))
}

unsafe extern "system" fn service_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            // One-shot: the loop arms the next one.
            // SAFETY: A timer of this window.
            let _ = unsafe { KillTimer(Some(hwnd), wparam.0) };
            wake(if wparam.0 == SCHEDULE_TIMER {
                WAKE_CHECK
            } else {
                WAKE_DEADLINE
            });
            LRESULT(0)
        }
        WM_TIMECHANGE => {
            wake(WAKE_CHECK);
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if PBT_RESUMED.contains(&wparam.0) {
                wake(WAKE_CHECK);
            }
            LRESULT(1)
        }
        WM_DISPLAYCHANGE => {
            wake(WAKE_PLACE);
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA => {
            wake(WAKE_PLACE);
            LRESULT(0)
        }
        // SAFETY: Default handling of the service window's other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn banner_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = hwnd.0 as isize;
    let push = |input: Input| INBOX.with(|inbox| inbox.borrow_mut().push((raw, input)));
    match msg {
        // A click answers the banner without taking the focus from the app in use.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            if TRACKING.with(Cell::get) != raw {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: Asks for the leave of this thread's own window.
                if unsafe { TrackMouseEvent(&mut track) }.is_ok() {
                    TRACKING.with(|tracking| tracking.set(raw));
                }
            }
            let (x, y) = point(lparam);
            push(Input::Move(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            TRACKING.with(|tracking| tracking.set(0));
            push(Input::Leave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // SAFETY: Captures the pointer for this thread's own window until the button is up.
            unsafe { SetCapture(hwnd) };
            let (x, y) = point(lparam);
            push(Input::Down(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: Releases this thread's capture.
            let _ = unsafe { ReleaseCapture() };
            let (x, y) = point(lparam);
            push(Input::Up(x, y));
            LRESULT(0)
        }
        // The Dock's capture has a new view of what is behind the glass (coalesced).
        WM_APP_LIVE_FRAME => {
            push(Input::Backdrop);
            LRESULT(0)
        }
        // SAFETY: Default handling of the banner's other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn register_class(name: PCWSTR, proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC) {
    // SAFETY: Registers a class of this module (a second registration fails harmlessly).
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: name,
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

/// The never-shown top-level window that hears the clock change and the computer wake (a
/// message-only window would not), and holds the service's timers.
fn create_service_window() -> Option<HWND> {
    let class = w!("MakoAlertService");
    register_class(class, Some(service_wnd_proc));
    // SAFETY: A hidden tool window owned by this thread.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Mako Alerts"),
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

fn run(
    commands: Receiver<Command>,
    look: AlertLook,
    capture: Option<CaptureSource>,
    ready: mpsc::SyncSender<isize>,
) {
    let Some(window) = create_service_window() else {
        let _ = ready.send(0);
        return;
    };
    let _ = ready.send(window.0 as isize);
    register_class(w!("MakoAlertBanner"), Some(banner_wnd_proc));
    let mut service = Service::new(window, look, capture);
    service.check();
    let frames = HighResTimer::new();
    let period = primary_refresh_period();
    let mut last = Instant::now();
    loop {
        let animating = service.animating();
        let frame = if animating {
            frames.as_ref().and_then(|timer| timer.arm(period))
        } else {
            None
        };
        let handles: Vec<HANDLE> = frame.into_iter().collect();
        let timeout = match (animating, handles.is_empty()) {
            (true, true) => period.as_millis().max(1) as u32,
            _ => INFINITE,
        };
        // SAFETY: Waits on this thread's queue and, while something moves, its frame timer.
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        let mut msg = MSG::default();
        // SAFETY: Takes and dispatches this thread's own messages.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                service.shut_down();
                return;
            }
            // SAFETY: As above.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Reload => service.check(),
                Command::Look(look) => service.set_look(*look),
                Command::Quit => {
                    service.shut_down();
                    return;
                }
            }
        }
        let woken = WAKE.with(|wake| wake.replace(0));
        if woken & WAKE_CHECK != 0 {
            service.check();
        }
        if woken & WAKE_PLACE != 0 {
            service.restack(true);
        }
        if woken & WAKE_DEADLINE != 0 {
            service.deadlines();
        }
        let inputs = INBOX.with(|inbox| std::mem::take(&mut *inbox.borrow_mut()));
        for (banner, input) in inputs {
            service.input(banner, input);
        }
        let now = Instant::now();
        let dt = if animating {
            now.duration_since(last).as_secs_f32().min(0.05)
        } else {
            period.as_secs_f32()
        };
        last = now;
        service.frame(dt);
    }
}

/// Where the stack goes: the top right of the main display's work area, under the top bar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    right: f32,
    top: f32,
    scale: f32,
}

impl Place {
    fn of_primary() -> Self {
        let monitor = primary_monitor_metrics();
        let s = monitor.dpi_scale.max(0.5);
        let work = monitor.work_area;
        let bar = monitor.screen_rect.y as f32 + (MENU_BAR_HEIGHT_DIP * s).round();
        Self {
            right: (work.x + work.width) as f32 - banner::GAP * s,
            top: (work.y as f32).max(bar) + banner::GAP * s,
            scale: s,
        }
    }

    /// The left of a banner's window.
    fn left(self, layout: &BannerLayout) -> i32 {
        (self.right - layout.card.x - layout.card.width).round() as i32
    }
}

/// What a banner's glass is made of.
enum Glass {
    /// The Dock's own glass: its shader refracts, shades and lights the live desktop the
    /// Dock's capture sees behind the banner.
    Shader(Box<MenuShader>),
    /// The system's blur behind the window, where the Dock's capture cannot be shared.
    Plain(Box<HostBackdrop>),
}

struct Banner {
    hwnd: HWND,
    glass: Glass,
    alert: Alert,
    layout: BannerLayout,
    slide: Slide,
    glide: Glide,
    left: i32,
    pointer: Pointer,
    /// When it stops ringing (an alarm then snoozes itself) or, for an event, closes.
    deadline: Option<Instant>,
    /// Rang its while unanswered; still on screen, without a sound.
    silenced: bool,
    mask: Vec<u32>,
    overlay: Vec<u32>,
    /// The words or buttons changed (the pointer, the theme): paint at the next frame.
    dirty: bool,
    /// Its words were painted light.
    light: bool,
    /// Last, so it goes after the glass drawn into it.
    _window: BannerWindow,
}

/// A banner's window, destroyed when its banner goes: after its glass lets go of it (a
/// banner's fields drop in order).
struct BannerWindow(HWND);

impl Drop for BannerWindow {
    fn drop(&mut self) {
        // SAFETY: Destroys this thread's own window.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Banner {
    fn id(&self) -> isize {
        self.hwnd.0 as isize
    }

    fn rings(&self) -> bool {
        self.alert.rings() && !self.silenced && !self.slide.closing()
    }

    fn close(&mut self, motion: bool) {
        self.slide.close();
        if !motion {
            self.slide.finish();
        }
        self.deadline = None;
    }

    /// Where the card and its parts are now, on their way in or out.
    fn layout_now(&self) -> BannerLayout {
        self.layout.slid(self.slide.offset(&self.layout))
    }

    /// How its words are drawn: as the theme has them, or as what is behind clear glass asks.
    fn text(&mut self, look: &AlertLook) -> GlassText {
        let card = self.layout.card;
        match &mut self.glass {
            Glass::Shader(shader) => {
                let area = [card.center_x(), card.center_y(), card.width * 0.5, card.height * 0.5];
                shader.text_over(area, &look.theme)
            }
            Glass::Plain(_) => GlassText::of_theme(&look.theme),
        }
    }

    /// Paints the words and buttons and shows them on the glass where it is now; `moved` when
    /// the glass moved in its window (a plain blur then takes its new mask).
    fn present(
        &mut self,
        text: &mut TextEngine,
        look: &AlertLook,
        moved: bool,
    ) -> windows::core::Result<()> {
        let (w, h) = (self.layout.width as usize, self.layout.height as usize);
        let strings = calendar_strings(look_language(look));
        let layout = self.layout_now();
        let plain = matches!(self.glass, Glass::Plain(_));
        let words = self.text(look);
        let dark = words.light;
        self.light = dark;
        let mut canvas = Canvas::new(&mut self.overlay, w, h);
        paint_overlay(
            &mut canvas,
            text,
            &layout,
            &self.alert,
            strings,
            banner_look(look, dark, plain),
            self.pointer,
        );
        self.dirty = false;
        let (glass, radius) = (layout.card, layout.radius());
        match &mut self.glass {
            Glass::Shader(shader) => {
                let material = shader_material(glass, radius, layout.scale, &look.theme)
                    .with_text(words, &look.theme);
                shader.present(Some(&self.overlay), material, false)?;
                Ok(())
            }
            Glass::Plain(backdrop) => {
                let rect = ScreenRect::new(0, 0, self.layout.width, self.layout.height);
                if moved {
                    paint_mask(&mut self.mask, w, h, glass, radius);
                    backdrop.present(rect, &self.mask, &self.overlay)
                } else {
                    backdrop.present_overlay(rect, &self.overlay)
                }
            }
        }
    }

    /// The Dock's capture saw the desktop behind the glass change: the glass shows it.
    fn present_backdrop(&mut self, look: &AlertLook) {
        let words = self.text(look);
        if words.moving || words.light != self.light {
            self.dirty = true;
        }
        if let Glass::Shader(shader) = &mut self.glass
            && !matches!(shader.present_backdrop(), Ok(true))
        {
            // Taken but not drawn (the display was busy): drawn with the next frame.
            self.dirty = true;
        }
    }

    fn move_to(&mut self, top: f32) {
        let top = top.round() as i32;
        // SAFETY: Moves this thread's own window; no activation, no restacking.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                self.left,
                top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if let Glass::Shader(shader) = &mut self.glass {
            shader.move_to(self.left, top);
        }
    }
}

/// The Dock's clear glass, as every popup of the Dock and the top bar is, shaped as `glass`
/// with corners of `radius`.
fn shader_material(glass: RectF, radius: f32, scale: f32, theme: &DockTheme) -> MenuMaterial {
    let frame = compute_fade_morph_frame(
        glass.center_x(),
        glass.center_y(),
        glass.width,
        glass.height,
        radius,
        1.0,
    );
    let mut morph_fx = frame.morph_fx;
    // Not the menus' paper-like frost.
    morph_fx[3] = 0.0;
    MenuMaterial::new(
        frame.body,
        frame.meniscus,
        morph_fx,
        frame.bead,
        [0.0; 4],
        [0.0, 0.0],
        scale,
        theme,
        &MenuPalette::for_dock_theme(theme),
    )
}

fn look_language(look: &AlertLook) -> shell_core::Language {
    look.appearance
        .menu_bar
        .language
        .resolve(system_ui_language())
}

fn banner_look(look: &AlertLook, dark: bool, plain: bool) -> BannerLook {
    let accent = match look.appearance.accent {
        AccentColor::Multicolor if dark => 0xFF_0A84FF,
        AccentColor::Multicolor => 0xFF_007AFF,
        accent => 0xFF00_0000 | accent.rgb(),
    };
    BannerLook {
        dark,
        accent,
        paints_glass: plain,
    }
}

/// The system's blur behind a banner without the Dock's glass: the frosted glass of the
/// menus, a little blurrier.
fn glass_tint(theme: &DockTheme) -> [f32; 4] {
    if theme.mode.is_dark() {
        [0.105, 0.112, 0.132, 0.52]
    } else {
        [0.97, 0.982, 0.996, 0.62]
    }
}

struct Service {
    window: HWND,
    data_path: PathBuf,
    runtime_path: PathBuf,
    data: CalendarData,
    runtime: Runtime,
    look: AlertLook,
    place: Place,
    /// Newest first: the first one sits on top of the stack.
    banners: Vec<Banner>,
    dcomp: Option<DCompContext>,
    /// The Dock's live view of the desktop, which the banners' glass refracts.
    capture: Option<CaptureSource>,
    text: Option<TextEngine>,
    /// The banner whose ring plays.
    sounding: Option<isize>,
}

impl Service {
    fn new(window: HWND, look: AlertLook, capture: Option<CaptureSource>) -> Self {
        let runtime_path = default_dock_config_path().with_file_name(store::RUNTIME_FILE);
        // The runtime is the service's own: a broken one is set aside and started over.
        let runtime = store::load::<Runtime>(&runtime_path)
            .map(|loaded| loaded.value)
            .unwrap_or_default();
        Self {
            window,
            data_path: default_calendar_data_path(),
            runtime_path,
            data: CalendarData::default(),
            runtime,
            look,
            place: Place::of_primary(),
            banners: Vec::new(),
            dcomp: None,
            capture,
            text: None,
            sounding: None,
        }
    }

    fn motion(&self) -> bool {
        self.look.appearance.animations.enabled
    }

    fn words(&self) -> AlertWords<'static> {
        let lang = look_language(&self.look);
        AlertWords {
            strings: calendar_strings(lang),
            ui: ui_strings(lang),
            h24: self
                .look
                .appearance
                .menu_bar
                .clock_24h
                .unwrap_or_else(system_prefers_24h_clock),
        }
    }

    /// Reads the app's data again, rings what came due, and sleeps until the next thing.
    fn check(&mut self) {
        let now = clock_now();
        match store::peek::<CalendarData>(&self.data_path) {
            Ok(data) => self.data = data,
            // Half written, or broken: the app sets it aside; ring from the last good copy.
            Err(err) => eprintln!("alerts: reading the calendar: {err}"),
        }
        let before = self.runtime.clone();
        prune(&mut self.runtime, &self.data);
        let due = due_now(&self.data, &self.runtime, now);
        let quiet = !due.is_empty() && query_dnd_enabled();
        let words = self.words();
        for item in due {
            let due_ms = due_instant(item, local_to_unix_ms);
            match alert_for(item, due_ms, &self.data, now, quiet, words) {
                Some(alert) => self.show(alert),
                None => crate::shell_diag(&format!("alerts: {:?} due, nothing to show", item.kind)),
            }
            mark_handled(&mut self.runtime, item);
        }
        advance(&mut self.runtime, now);
        self.save_runtime(&before);
        self.arm(now);
    }

    /// Sets the one timer for the next thing due.
    fn arm(&mut self, now: Now) {
        let delay = next_due(&self.data, &self.runtime, now, local_to_unix_ms)
            .map_or(MAX_SLEEP_MS, |(_, at)| {
                at.saturating_sub(now.unix_ms) + WAKE_MARGIN_MS
            })
            .clamp(WAKE_MARGIN_MS, MAX_SLEEP_MS);
        // SAFETY: A timer of this thread's own window.
        unsafe { SetTimer(Some(self.window), SCHEDULE_TIMER, delay as u32, None) };
    }

    /// Writes the runtime when it changed, and tells an open Calendar when what it shows did
    /// (an alarm that rang once is off now).
    fn save_runtime(&mut self, before: &Runtime) {
        if self.runtime == *before {
            return;
        }
        if let Err(err) = store::save(&self.runtime_path, &self.runtime) {
            eprintln!("alerts: saving the runtime: {err}");
        }
        if self.runtime.alarm_fired != before.alarm_fired
            || self.runtime.snoozed != before.snoozed
            || self.runtime.timers_done != before.timers_done
        {
            let _ = std::thread::Builder::new()
                .name("mako-alerts-tell".into())
                .spawn(|| {
                    // Only an open Calendar needs it; a closed one reads the file when it opens.
                    let _ = send_calendar_message(
                        &default_calendar_pipe_name(),
                        &CalendarMessage::RuntimeChanged,
                    );
                });
        }
    }

    fn open_banners(&self) -> usize {
        self.banners.iter().filter(|b| !b.slide.closing()).count()
    }

    fn show(&mut self, alert: Alert) {
        let motion = self.motion();
        // The same alarm ringing again replaces its banner.
        for banner in &mut self.banners {
            if banner.alert.item == alert.item
                && banner.alert.kind == alert.kind
                && !banner.slide.closing()
            {
                banner.close(motion);
            }
        }
        // Room for one more: the oldest gives way.
        while self.open_banners() >= MAX_BANNERS {
            let Some(oldest) = self.banners.iter().rposition(|b| !b.slide.closing()) else {
                break;
            };
            self.unanswered(oldest);
            self.banners[oldest].close(motion);
        }
        match self.create_banner(alert.clone()) {
            Some(banner) => {
                let glass = match banner.glass {
                    Glass::Shader(_) => "the Dock's",
                    Glass::Plain(_) => "plain",
                };
                crate::shell_diag(&format!(
                    "alerts: {:?} banner shown (late={}, sound={:?}, {glass} glass)",
                    alert.kind, alert.late, alert.sound
                ));
                self.banners.insert(0, banner);
                self.restack(false);
                if alert.sound == AlertSound::Chime && self.sounding.is_none() {
                    play(AlertSound::Chime, false);
                }
                self.resound();
                self.arm_deadlines();
            }
            // No glass on this system: ring once, so nothing rings with no way to stop it.
            None => {
                crate::shell_diag(&format!("alerts: {:?} rang once, no banner", alert.kind));
                play(alert.sound, false);
            }
        }
    }

    fn create_banner(&mut self, alert: Alert) -> Option<Banner> {
        if self.dcomp.is_none() {
            self.dcomp = DCompContext::new();
        }
        if self.text.is_none() {
            self.text = Some(TextEngine::from_system_fonts(
                &Win32FontSource.load_ui_fonts(),
            ));
        }
        let place = Place::of_primary();
        self.place = place;
        let layout = BannerLayout::new(place.scale, alert.actions.len());
        let left = place.left(&layout);
        let top = slot_top(place.top, 0, place.scale);
        let rect = ScreenRect::new(left, top.round() as i32, layout.width, layout.height);
        // SAFETY: A popup of this thread that never activates; destroyed with its `Banner`.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("MakoAlertBanner"),
                w!("Mako Alert"),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                None,
                None,
                GetModuleHandleW(None).ok().map(Into::into),
                None,
            )
        }
        .inspect_err(|err| crate::shell_diag(&format!("alerts: banner window: {err}")))
        .ok()?;
        // Seen by screen capture like any window (never excluded).
        // SAFETY: This thread's own window.
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
        if self.dcomp.is_none() {
            crate::shell_diag("alerts: no DirectComposition device");
        }
        let glass = self
            .shader_glass(hwnd, rect)
            .or_else(|| self.plain_glass(hwnd, rect));
        let Some(glass) = glass else {
            // SAFETY: The window made above.
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };
        let pixels = (layout.width * layout.height) as usize;
        // Only a plain blur takes a mask.
        let mask = match glass {
            Glass::Plain(_) => vec![0; pixels],
            Glass::Shader(_) => Vec::new(),
        };
        let now = Instant::now();
        let deadline = if alert.rings() {
            Some(now + Duration::from_millis(RING_FOR_MS))
        } else if alert.closes_itself() {
            Some(now + Duration::from_millis(shell_core::calendar::alerts::REMINDER_SHOWS_MS))
        } else {
            None
        };
        let mut banner = Banner {
            hwnd,
            glass,
            alert,
            layout,
            slide: if self.motion() {
                Slide::opening()
            } else {
                Slide::opened()
            },
            glide: Glide::at(top),
            left,
            pointer: Pointer::default(),
            deadline,
            silenced: false,
            mask,
            overlay: vec![0; pixels],
            dirty: false,
            light: false,
            _window: BannerWindow(hwnd),
        };
        let text = self.text.as_mut()?;
        banner.present(text, &self.look, true).ok()?;
        // SAFETY: Shows this thread's window without activating it, above the apps.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        Some(banner)
    }

    /// The Dock's glass for the banner `hwnd` at `rect`: only with the Dock's DWM capture,
    /// which leaves the banner out of what the glass refracts while screen capture still sees
    /// it (the older capture would need the banner hidden from screen capture).
    fn shader_glass(&self, hwnd: HWND, rect: ScreenRect) -> Option<Glass> {
        let capture = self.capture.as_ref()?;
        let dcomp = self.dcomp.as_ref()?;
        if !capture.uses_dwm_visual() || !set_excluded_from_live_preview(hwnd, true) {
            return None;
        }
        match MenuShader::new(dcomp, hwnd, rect, Some(capture)) {
            Ok(shader) => {
                if let Some(ready) = shader.waitable_handle() {
                    // SAFETY: The new swap chain's own frame-latency event.
                    let _ = unsafe { WaitForSingleObject(ready, 100) };
                }
                Some(Glass::Shader(Box::new(shader)))
            }
            Err(err) => {
                crate::shell_diag(&format!("alerts: banner shader: {err}"));
                set_excluded_from_live_preview(hwnd, false);
                None
            }
        }
    }

    /// The system's blur behind the banner `hwnd` at `rect`, frosted as the menus are.
    fn plain_glass(&self, hwnd: HWND, rect: ScreenRect) -> Option<Glass> {
        let theme = &self.look.theme;
        let dxgi = self
            .dcomp
            .as_ref()?
            .dxgi_device()
            .inspect_err(|err| crate::shell_diag(&format!("alerts: DXGI device: {err}")))
            .ok()?;
        let (tint, tone_curve) = MenuPalette::for_dock_theme(theme).plain(theme, glass_tint(theme));
        HostBackdrop::new_menu(
            hwnd,
            rect,
            &dxgi,
            theme.mode,
            tint,
            theme.glass.blurred(theme.mode, BANNER_BLUR),
            theme.glass.saturation_boost,
            tone_curve,
        )
        .inspect_err(|err| crate::shell_diag(&format!("alerts: banner glass: {err}")))
        .ok()
        .map(|backdrop| Glass::Plain(Box::new(backdrop)))
    }

    /// Sends every banner still open to its place down the stack; `moved` when the display
    /// changed, which also moves them sideways at once.
    fn restack(&mut self, moved: bool) {
        if moved {
            self.place = Place::of_primary();
        }
        let place = self.place;
        let motion = self.motion();
        let mut slot = 0;
        for banner in &mut self.banners {
            if banner.slide.closing() {
                continue;
            }
            banner.glide.target = slot_top(place.top, slot, place.scale);
            if moved || !motion {
                banner.left = place.left(&banner.layout);
                banner.glide = Glide::at(banner.glide.target);
                banner.move_to(banner.glide.at);
            }
            crate::z_order::keep_on_top(banner.hwnd);
            slot += 1;
        }
    }

    /// The newest banner that rings is heard; when none does, silence.
    fn resound(&mut self) {
        let next = self
            .banners
            .iter()
            .find(|banner| banner.rings())
            .map(|banner| (banner.id(), banner.alert.sound));
        match next {
            Some((id, sound)) if self.sounding != Some(id) => {
                play(sound, true);
                self.sounding = Some(id);
            }
            Some(_) => {}
            None => {
                if self.sounding.take().is_some() {
                    hush();
                }
            }
        }
    }

    fn arm_deadlines(&mut self) {
        let next = self.banners.iter().filter_map(|b| b.deadline).min();
        // SAFETY: A timer of this thread's own window.
        unsafe {
            match next {
                Some(at) => {
                    let ms = at.saturating_duration_since(Instant::now()).as_millis() as u32;
                    SetTimer(Some(self.window), DEADLINE_TIMER, ms.max(10), None);
                }
                None => {
                    let _ = KillTimer(Some(self.window), DEADLINE_TIMER);
                }
            }
        }
    }

    /// An alarm nobody answered snoozes itself (a few times); a timer falls silent.
    fn unanswered(&mut self, index: usize) -> bool {
        let banner = &mut self.banners[index];
        banner.deadline = None;
        let (kind, item, rings) = (banner.alert.kind, banner.alert.item, banner.rings());
        if kind == AlertKind::Alarm && rings {
            let before = self.runtime.clone();
            if schedule::auto_snooze(&mut self.runtime, item, clock_now(), MAX_AUTO_SNOOZES) {
                self.save_runtime(&before);
                self.arm(clock_now());
                return true;
            }
        }
        let banner = &mut self.banners[index];
        banner.silenced = true;
        banner.dirty = true;
        false
    }

    fn deadlines(&mut self) {
        let now = Instant::now();
        let motion = self.motion();
        for index in 0..self.banners.len() {
            let banner = &self.banners[index];
            let Some(deadline) = banner.deadline else {
                continue;
            };
            if deadline > now || banner.slide.closing() {
                continue;
            }
            if banner.alert.kind == AlertKind::Reminder {
                // Not while the pointer rests on it: it is being read.
                if banner.pointer.hover.is_none() {
                    self.banners[index].close(motion);
                }
                continue;
            }
            if self.unanswered(index) {
                self.banners[index].close(motion);
            }
        }
        self.restack(false);
        self.resound();
        self.arm_deadlines();
    }

    fn input(&mut self, id: isize, input: Input) {
        let Some(index) = self.banners.iter().position(|b| b.id() == id) else {
            return;
        };
        let banner = &mut self.banners[index];
        if let Input::Backdrop = input {
            banner.present_backdrop(&self.look);
            return;
        }
        if banner.slide.closing() {
            return;
        }
        let before = banner.pointer;
        let mut act = None;
        match input {
            Input::Move(x, y) => banner.pointer.hover = banner.layout_now().hit(x, y),
            Input::Down(x, y) => {
                banner.pointer.hover = banner.layout_now().hit(x, y);
                banner.pointer.pressed = banner.pointer.hover;
            }
            Input::Up(x, y) => {
                let at = banner.layout_now().hit(x, y);
                if at.is_some() && at == banner.pointer.pressed {
                    act = at;
                }
                banner.pointer.pressed = None;
                banner.pointer.hover = at;
            }
            Input::Leave => {
                banner.pointer = Pointer::default();
                // Read to the end: a moment more before an event's alert goes.
                if let Some(deadline) = banner.deadline.as_mut() {
                    *deadline = (*deadline).max(Instant::now() + Duration::from_secs(3));
                }
            }
            Input::Backdrop => {}
        }
        if banner.pointer != before {
            banner.dirty = true;
        }
        let action = match act {
            Some(Part::Button(i)) => banner.alert.actions.get(i).copied(),
            Some(Part::Body) if banner.alert.kind == AlertKind::Reminder => Some(AlertAction::Open),
            _ => None,
        };
        if let Some(action) = action {
            self.answer(index, action);
        }
        self.arm_deadlines();
    }

    fn answer(&mut self, index: usize, action: AlertAction) {
        let alert = self.banners[index].alert.clone();
        let before = self.runtime.clone();
        match action {
            AlertAction::Snooze => schedule::snooze(&mut self.runtime, alert.item, clock_now()),
            AlertAction::Stop if alert.kind == AlertKind::Alarm => {
                schedule::stop(&mut self.runtime, alert.item);
            }
            AlertAction::Restart => {
                crate::tracker::spawn_open_calendar(CalendarMessage::RestartTimer {
                    timer: alert.item,
                })
            }
            AlertAction::Open => {
                if let Some(date) = alert.date {
                    crate::tracker::spawn_open_calendar(CalendarMessage::ShowEvent {
                        event: alert.item,
                        date,
                    });
                }
            }
            AlertAction::Stop | AlertAction::Close => {}
        }
        self.save_runtime(&before);
        self.arm(clock_now());
        let motion = self.motion();
        self.banners[index].close(motion);
        self.restack(false);
        self.resound();
    }

    fn set_look(&mut self, look: AlertLook) {
        self.look = look;
        let theme = &self.look.theme;
        for banner in &mut self.banners {
            // The Dock's glass takes the theme with each frame.
            if let Glass::Plain(backdrop) = &mut banner.glass {
                let (tint, tone_curve) =
                    MenuPalette::for_dock_theme(theme).plain(theme, glass_tint(theme));
                let _ = backdrop.set_menu_theme(
                    theme.mode,
                    tint,
                    theme.glass.blurred(theme.mode, BANNER_BLUR),
                    theme.glass.saturation_boost,
                    tone_curve,
                );
            }
            banner.dirty = true;
        }
        if !self.motion() {
            for banner in &mut self.banners {
                banner.slide.finish();
                banner.glide = Glide::at(banner.glide.target);
            }
        }
    }

    fn animating(&self) -> bool {
        self.banners
            .iter()
            .any(|b| !b.slide.settled() || !b.glide.settled() || b.dirty)
    }

    /// One frame: banners slide in or out and glide to their places, and what changed
    /// is painted. Nothing at all once every banner is at rest.
    fn frame(&mut self, dt: f32) {
        let Some(text) = self.text.as_mut() else {
            return;
        };
        for banner in &mut self.banners {
            let sliding = !banner.slide.settled();
            if sliding {
                banner.slide.step(dt);
            }
            if !banner.glide.settled() {
                banner.glide.step(dt);
                banner.move_to(banner.glide.at);
            }
            if (sliding || banner.dirty)
                && let Err(err) = banner.present(text, &self.look, sliding)
            {
                eprintln!("alerts: presenting a banner: {err}");
                banner.slide.finish();
            }
        }
        let before = self.banners.len();
        self.banners.retain(|banner| !banner.slide.closed());
        if self.banners.len() != before {
            self.restack(false);
            self.resound();
        }
        if self.banners.is_empty() {
            // Nothing on screen: the graphics device and the fonts' glyphs go too.
            self.dcomp = None;
            self.text = None;
        }
    }

    fn shut_down(&mut self) {
        if self.sounding.take().is_some() {
            hush();
        }
        self.banners.clear();
        // SAFETY: This thread's own window and timers.
        unsafe {
            let _ = KillTimer(Some(self.window), SCHEDULE_TIMER);
            let _ = KillTimer(Some(self.window), DEADLINE_TIMER);
            let _ = DestroyWindow(self.window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::banner::MARGIN;
    use super::*;

    /// A desktop behind a banner of `w` by `h`: a wallpaper, a white page of text, or a dark
    /// window of text; opaque BGRA.
    fn desktop(kind: usize, w: u32, h: u32) -> Vec<u32> {
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = match kind {
                        0 => {
                            let blob = (-((u - 0.7).powi(2) + (v - 0.3).powi(2)) * 9.0).exp();
                            (
                                (70.0 + 170.0 * u + 40.0 * blob) as u32,
                                (60.0 + 60.0 * v + 120.0 * blob) as u32,
                                (190.0 - 120.0 * u + 30.0 * blob) as u32,
                            )
                        }
                        1 if line => (40, 40, 44),
                        1 => (255, 255, 255),
                        _ if line => (206, 210, 218),
                        _ => (30, 31, 34),
                    };
                    0xFF00_0000 | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
                })
            })
            .collect()
    }

    /// Renders banners through the Dock's real glass shader (a headless D3D11 device, no
    /// window) over a wallpaper, a white page and a dark window, light beside dark:
    /// `MAKO_ALERT_SNAPSHOT_DIR=<dir> cargo test -p platform-windows alert_glass_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn alert_glass_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        use shell_core::calendar::{Due, DueKind, DueTime};
        let Some(dir) = std::env::var_os("MAKO_ALERT_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        let strings = calendar_strings(shell_core::Language::PtBr);
        let ring = Alert {
            due: Due {
                kind: DueKind::Alarm(1),
                time: DueTime::Local(Date::new(2026, 12, 7).at(7, 0)),
            },
            kind: AlertKind::Alarm,
            item: 1,
            title: "Academia".into(),
            detail: "07:00".into(),
            sound: AlertSound::Ring(1),
            late: false,
            color: None,
            actions: vec![AlertAction::Snooze, AlertAction::Stop],
            date: None,
        };
        let mut reminder = ring.clone();
        reminder.kind = AlertKind::Reminder;
        reminder.title = "Dentista".into();
        reminder.detail = "Em 15 min · 15:30 – 16:15".into();
        reminder.color = Some(0xFF_0A84FF);
        reminder.actions = vec![AlertAction::Close, AlertAction::Open];
        let mut arriving = Slide::opening();
        for _ in 0..10 {
            arriving.step(1.0 / 120.0);
        }
        let hover = Pointer {
            hover: Some(Part::Button(1)),
            pressed: None,
        };
        let shots = [
            ("alarm", &ring, Slide::opened(), Pointer::default(), 1.0f32),
            ("reminder-hover", &reminder, Slide::opened(), hover, 1.0),
            ("alarm-sliding", &ring, arriving, Pointer::default(), 1.0),
            (
                "alarm-1.5x",
                &ring,
                Slide::opened(),
                Pointer::default(),
                1.5,
            ),
        ];
        for (shot, alert, slide, pointer, scale) in &shots {
            let layout = BannerLayout::new(*scale, alert.actions.len());
            let (w, h) = (layout.width as u32, layout.height as u32);
            let layout = layout.slid(slide.offset(&layout));
            // Rows: the backdrops; columns: light, then dark.
            let (sheet_w, sheet_h) = (w as usize * 2, h as usize * 3);
            let mut sheet = vec![0u8; sheet_w * sheet_h * 3];
            for (col, theme) in [DockTheme::light(), DockTheme::dark()].iter().enumerate() {
                let look = BannerLook {
                    dark: theme.mode.is_dark(),
                    accent: 0xFF_0A84FF,
                    paints_glass: false,
                };
                let mut overlay = vec![0u32; (w * h) as usize];
                paint_overlay(
                    &mut Canvas::new(&mut overlay, w as usize, h as usize),
                    &mut text,
                    &layout,
                    alert,
                    strings,
                    look,
                    *pointer,
                );
                let material = shader_material(layout.card, layout.radius(), *scale, theme);
                for row in 0..3 {
                    let backdrop = desktop(row, w, h);
                    let out = gpu.render((w, h), &backdrop, &overlay, material).unwrap();
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            let (px, bg) = (out[y * w as usize + x], backdrop[y * w as usize + x]);
                            let a = (px >> 24) as f32 / 255.0;
                            let at = ((row * h as usize + y) * sheet_w + col * w as usize + x) * 3;
                            for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                                let fg = ((px >> shift) & 0xFF) as f32;
                                let under = ((bg >> shift) & 0xFF) as f32;
                                sheet[at + i] =
                                    (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                }
            }
            std::fs::write(
                dir.join(format!("glass-{shot}.png")),
                crate::test_png::encode_png(sheet_w as u32, sheet_h as u32, &sheet),
            )
            .unwrap();
        }
    }

    #[test]
    fn a_minute_of_the_wall_clock_is_the_instant_it_happens_here() {
        let now = clock_now();
        let at = local_to_unix_ms(now.local);
        // The minute begun before now, by less than a minute.
        assert!(at <= now.unix_ms + 1_000, "{at} {}", now.unix_ms);
        assert!(now.unix_ms - at < 61_000, "{at} {}", now.unix_ms);
        let later = local_to_unix_ms(now.local.add_minutes(90));
        assert_eq!(later - at, 90 * 60_000);
    }

    #[test]
    fn the_stack_sits_under_the_top_bar_at_the_right_edge() {
        let place = Place::of_primary();
        let monitor = primary_monitor_metrics();
        let layout = BannerLayout::new(place.scale, 2);
        let left = place.left(&layout);
        let card_right = left as f32 + layout.card.x + layout.card.width;
        let work_right = (monitor.work_area.x + monitor.work_area.width) as f32;
        assert!(card_right <= work_right && work_right - card_right < 30.0 * place.scale);
        let first = slot_top(place.top, 0, place.scale) + (MARGIN * place.scale).round();
        assert!(first >= monitor.work_area.y as f32);
        assert!(first >= monitor.screen_rect.y as f32 + MENU_BAR_HEIGHT_DIP * place.scale);
    }
}
