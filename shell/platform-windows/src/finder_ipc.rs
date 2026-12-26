//! The pipes of Mako's own programs, `\\.\pipe\mako-<program>-<user>`: the Dock's, and one of each
//! app's. All are guarded as the one of `mako-ctl` is, and `control::pipe` says who is heard on
//! which.

use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_ipc::{
    ActivityMessage, CalculatorMessage, CalendarMessage, DesktopMessage, DockMessage,
    FinderMessage, MediaMessage, NotesMessage, SettingsMessage, SpaceMessage,
    default_activity_pipe_name, default_calculator_pipe_name, default_calendar_pipe_name,
    default_desktop_pipe_name, default_dock_pipe_name, default_media_pipe_name,
    default_notes_pipe_name, default_pipe_name, default_settings_pipe_name,
    default_space_pipe_name,
};

use crate::app_window::AppWakeHandle;
use crate::calculator::layered_host::CalcWakeHandle;
use crate::control::pipe::{Listener, Message, Stop, Turn};
use crate::finder_window::FinderWakeHandle;
use crate::probe_dwm_visual::capture_log;
use crate::window::DockWakeHandle;

#[cfg(test)]
mod tests;

/// When a name that another still has is tried again.
const NAME_AGAIN: Duration = Duration::from_millis(200);
/// A program that keeps being refused is written down once in this long.
const REFUSED_AGAIN: Duration = Duration::from_secs(60);

/// A pipe listened to on a thread of its own, until this is dropped.
struct PipeListener {
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

impl PipeListener {
    fn start<T: Message + 'static>(
        name: &str,
        hear: impl FnMut(T) + Send + 'static,
        log: fn(&str),
    ) -> Option<Self> {
        let stop = Stop::new()?;
        let (name, told) = (name.to_string(), stop.clone());
        let thread = std::thread::Builder::new()
            .name(format!("mako-{}-ipc", T::PIPE))
            .spawn(move || listen(&name, &told, hear, log))
            .ok()?;
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Drop for PipeListener {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Hands over what the pipe `name` hears, until told to stop.
fn listen<T: Message>(name: &str, stop: &Stop, mut hear: impl FnMut(T), log: fn(&str)) {
    let mut complain = log;
    let mut listener = loop {
        if let Some(listener) = Listener::<T>::create(name, stop, complain) {
            break listener;
        }
        // Once will do.
        complain = |_| {};
        if stop.within(NAME_AGAIN) {
            return;
        }
    };
    let mut noted: Option<Instant> = None;
    loop {
        match listener.next(None) {
            Turn::Stop => return,
            Turn::Nobody => {}
            Turn::Asked(message) => match message.answer() {
                Some(answer) => listener.answer(&answer, true),
                None => hear(message),
            },
            Turn::Refused(why) => {
                if noted.is_none_or(|noted| noted.elapsed() >= REFUSED_AGAIN) {
                    noted = Some(Instant::now());
                    log(&format!("{}: a message was refused, {why:?}", T::PIPE));
                }
            }
        }
    }
}

/// Leaves what is heard for the thread of a window, and wakes it.
fn hand_over<T>(tx: Sender<T>, wake: impl Fn()) -> impl FnMut(T) {
    move |message| {
        let _ = tx.send(message);
        wake();
    }
}

/// Listens on `\\.\pipe\mako-finder-<user>` for the Finder. A `Ping` is answered right there.
pub struct FinderIpcServer {
    _listener: PipeListener,
}

impl FinderIpcServer {
    pub fn start(tx: Sender<DockMessage>, wake: FinderWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-dock-<user>` for the Dock.
pub struct DockIpcServer {
    _listener: PipeListener,
}

impl DockIpcServer {
    pub fn start(tx: Sender<FinderMessage>, wake: DockWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_dock_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-desktop-<user>` for the desktop.
pub(crate) struct DesktopIpcServer {
    _listener: PipeListener,
}

impl DesktopIpcServer {
    pub(crate) fn start(hear: impl Fn(DesktopMessage) + Send + 'static) -> Option<Self> {
        let listener = PipeListener::start(&default_desktop_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-settings-<user>` for the Settings app.
pub struct SettingsIpcServer {
    _listener: PipeListener,
}

impl SettingsIpcServer {
    pub fn start(tx: Sender<SettingsMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_settings_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-space-<user>` for Mako Space.
pub struct SpaceIpcServer {
    _listener: PipeListener,
}

impl SpaceIpcServer {
    pub fn start(tx: Sender<SpaceMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_space_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-calendar-<user>` for the Calendar.
pub struct CalendarIpcServer {
    _listener: PipeListener,
}

impl CalendarIpcServer {
    pub fn start(tx: Sender<CalendarMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_calendar_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-notes-<user>` for Mako Notes.
pub struct NotesIpcServer {
    _listener: PipeListener,
}

impl NotesIpcServer {
    pub fn start(tx: Sender<NotesMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_notes_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-activity-<user>` for the Activity Monitor.
pub struct ActivityIpcServer {
    _listener: PipeListener,
}

impl ActivityIpcServer {
    pub fn start(tx: Sender<ActivityMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_activity_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-media-<user>` for Mako Media.
pub struct MediaIpcServer {
    _listener: PipeListener,
}

impl MediaIpcServer {
    pub fn start(tx: Sender<MediaMessage>, wake: AppWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_media_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}

/// Listens on `\\.\pipe\mako-calculator-<user>` for Mako Calculator (zero-D3D11 host).
pub struct CalculatorIpcServer {
    _listener: PipeListener,
}

impl CalculatorIpcServer {
    pub(crate) fn start(tx: Sender<CalculatorMessage>, wake: CalcWakeHandle) -> Option<Self> {
        let hear = hand_over(tx, move || wake.wake());
        let listener = PipeListener::start(&default_calculator_pipe_name(), hear, capture_log)?;
        Some(Self { _listener: listener })
    }
}
