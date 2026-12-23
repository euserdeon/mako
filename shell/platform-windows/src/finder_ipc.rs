//! Windows named-pipe IPC servers: Finder (`\\.\pipe\mako-finder-<user>`), Dock
//! (`\\.\pipe\mako-dock-<user>`) and Settings (`\\.\pipe\mako-settings-<user>`).
//!
//! The Dock's is always there, and the Dock may be an administrator: it is guarded as the one of
//! `mako-ctl` is (`control::pipe`), and hears Mako's own programs alone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_ipc::{
    ActivityMessage, CalendarMessage, DesktopMessage, DockMessage, FinderMessage, NotesMessage,
    SettingsMessage, SpaceMessage, decode_line, default_activity_pipe_name,
    default_calendar_pipe_name, default_desktop_pipe_name, default_dock_pipe_name,
    default_notes_pipe_name, default_pipe_name, default_settings_pipe_name,
    default_space_pipe_name, encode_line,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_OVERLAPPED, FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::PCWSTR;

use crate::app_window::AppWakeHandle;
use crate::control::pipe::{Listener, Stop, Turn};
use crate::finder_window::FinderWakeHandle;
use crate::probe_dwm_visual::capture_log;
use crate::tracker::to_wide_null;
use crate::window::DockWakeHandle;

#[cfg(test)]
mod tests;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes owned Win32 kernel handle exactly once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// One listener thread on a named pipe: accepts a connection, reads one JSON line,
/// hands it to `on_line` (which may write a reply), disconnects, repeats.
struct PipeServer {
    stop_flag: Arc<AtomicBool>,
    stop_event_raw: isize,
    thread: Option<JoinHandle<()>>,
}

impl PipeServer {
    fn start<F>(thread_name: &str, pipe_name: String, mut on_line: F) -> Option<Self>
    where
        F: FnMut(&str, HANDLE) + Send + 'static,
    {
        // SAFETY: Creates a manual-reset event used to wake and shut down the pipe listener cleanly.
        let stop_event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_event_raw = stop_event.0 as isize;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_bg = Arc::clone(&stop_flag);

        let thread = std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let stop_h = HANDLE(stop_event_raw as *mut std::ffi::c_void);
                let _stop_guard = OwnedHandle(stop_h);
                let wide_pipe = to_wide_null(&pipe_name);

                while !stop_flag_bg.load(Ordering::Acquire) {
                    // SAFETY: `wide_pipe` is NUL-terminated UTF-16.
                    let pipe = unsafe {
                        CreateNamedPipeW(
                            PCWSTR(wide_pipe.as_ptr()),
                            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            4096,
                            4096,
                            0,
                            crate::elevation::for_the_user(),
                        )
                    };
                    if pipe.is_invalid() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                    let pipe_guard = OwnedHandle(pipe);

                    // SAFETY: Creates the manual-reset event for this connection's overlapped I/O.
                    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
                        continue;
                    };
                    let _io_guard = OwnedHandle(io_event);
                    let mut overlapped = OVERLAPPED {
                        hEvent: io_event,
                        ..Default::default()
                    };

                    // SAFETY: Overlapped `ConnectNamedPipe` waits asynchronously until a client connects.
                    let connected = match unsafe { ConnectNamedPipe(pipe, Some(&mut overlapped)) } {
                        Ok(()) => true,
                        Err(_) => {
                            let err = unsafe { GetLastError() };
                            if err == ERROR_PIPE_CONNECTED {
                                true
                            } else if err == ERROR_IO_PENDING {
                                let handles = [io_event, stop_h];
                                // SAFETY: Waits for either a client connection or clean shutdown signal.
                                let wait =
                                    unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                                if wait == WAIT_OBJECT_0 {
                                    let mut transferred = 0u32;
                                    // SAFETY: The connect completed on this pipe and overlapped.
                                    unsafe {
                                        GetOverlappedResult(
                                            pipe,
                                            &overlapped,
                                            &mut transferred,
                                            false,
                                        )
                                        .is_ok()
                                    }
                                } else {
                                    // SAFETY: Cancels the pending connect before the handles drop.
                                    unsafe {
                                        let _ = CancelIoEx(pipe, Some(&overlapped));
                                    }
                                    false
                                }
                            } else {
                                false
                            }
                        }
                    };

                    if stop_flag_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if !connected {
                        continue;
                    }

                    if let Some(line) = read_pipe_line(pipe) {
                        on_line(&line, pipe);
                    }

                    // SAFETY: Disconnects client cleanly before closing this pipe instance handle.
                    unsafe {
                        let _ = FlushFileBuffers(pipe);
                        let _ = DisconnectNamedPipe(pipe);
                    }
                    drop(pipe_guard);
                }
            })
            .ok()?;

        Some(Self {
            stop_flag,
            stop_event_raw,
            thread: Some(thread),
        })
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.stop_event_raw != 0 {
            let stop_h = HANDLE(self.stop_event_raw as *mut std::ffi::c_void);
            // SAFETY: Signals shutdown event owned by the listener thread before joining.
            let _ = unsafe { SetEvent(stop_h) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-finder-<user>`.
///
/// Responds to `DockMessage::Ping` with `FinderMessage::Pong` immediately and forwards
/// all other `DockMessage` commands to the Finder UI thread via `mpsc::Sender` + `FinderWakeHandle`.
pub struct FinderIpcServer {
    _server: PipeServer,
}

impl FinderIpcServer {
    pub fn start(tx: Sender<DockMessage>, wake: FinderWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<DockMessage>,
        wake: FinderWakeHandle,
    ) -> Option<Self> {
        let server =
            PipeServer::start(
                "mako-finder-ipc",
                pipe_name,
                move |line, pipe| match decode_line::<DockMessage>(line) {
                    Ok(DockMessage::Ping) => {
                        if let Ok(reply) = encode_line(&FinderMessage::Pong) {
                            write_pipe_bytes(pipe, reply.as_bytes());
                        }
                    }
                    Ok(other) => {
                        let _ = tx.send(other);
                        wake.wake();
                    }
                    Err(_) => {}
                },
            )?;
        Some(Self { _server: server })
    }
}

/// When a name that another still has is tried again.
const NAME_AGAIN: Duration = Duration::from_millis(200);
/// A program that keeps being refused is written down once in this long.
const REFUSED_AGAIN: Duration = Duration::from_secs(60);

/// Background named-pipe server listening on `\\.\pipe\mako-dock-<user>` for messages
/// to the Dock (from Mako's other programs).
pub struct DockIpcServer {
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

impl DockIpcServer {
    pub fn start(tx: Sender<FinderMessage>, wake: DockWakeHandle) -> Option<Self> {
        let hear = move |message| {
            let _ = tx.send(message);
            wake.wake();
        };
        Self::listen(&default_dock_pipe_name(), hear, capture_log)
    }

    fn listen(
        name: &str,
        hear: impl FnMut(FinderMessage) + Send + 'static,
        log: fn(&str),
    ) -> Option<Self> {
        let stop = Stop::new()?;
        let (name, told) = (name.to_string(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("mako-dock-ipc".into())
            .spawn(move || listen_to_mako(&name, &told, hear, log))
            .ok()?;
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Drop for DockIpcServer {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Hands over what the pipe `name` hears, until told to stop.
fn listen_to_mako(
    name: &str,
    stop: &Stop,
    mut hear: impl FnMut(FinderMessage),
    log: fn(&str),
) {
    let mut complain = log;
    let mut listener = loop {
        if let Some(listener) = Listener::create(name, stop, complain) {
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
            Turn::Asked(message) => hear(message),
            Turn::Refused(why) => {
                if noted.is_none_or(|noted| noted.elapsed() >= REFUSED_AGAIN) {
                    noted = Some(Instant::now());
                    log(&format!("dock: a message was refused, {why:?}"));
                }
            }
        }
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-settings-<user>` for the
/// Settings app (single-instance focus requests and appearance changes from the Dock).
pub struct SettingsIpcServer {
    _server: PipeServer,
}

impl SettingsIpcServer {
    pub fn start(tx: Sender<SettingsMessage>, wake: AppWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_settings_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<SettingsMessage>,
        wake: AppWakeHandle,
    ) -> Option<Self> {
        let server = PipeServer::start("mako-settings-ipc", pipe_name, move |line, _| {
            if let Ok(msg) = decode_line::<SettingsMessage>(line) {
                let _ = tx.send(msg);
                wake.wake();
            }
        })?;
        Some(Self { _server: server })
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-desktop-<user>` for the desktop.
pub(crate) struct DesktopIpcServer {
    _server: PipeServer,
}

impl DesktopIpcServer {
    pub(crate) fn start(hear: impl Fn(DesktopMessage) + Send + 'static) -> Option<Self> {
        let pipe = default_desktop_pipe_name();
        let server = PipeServer::start("mako-desktop-ipc", pipe, move |line, _| {
            if let Ok(message) = decode_line::<DesktopMessage>(line) {
                hear(message);
            }
        })?;
        Some(Self { _server: server })
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-space-<user>` for Mako Space.
pub struct SpaceIpcServer {
    _server: PipeServer,
}

impl SpaceIpcServer {
    pub fn start(tx: Sender<SpaceMessage>, wake: AppWakeHandle) -> Option<Self> {
        let server = PipeServer::start(
            "mako-space-ipc",
            default_space_pipe_name(),
            move |line, _| {
                if let Ok(msg) = decode_line::<SpaceMessage>(line) {
                    let _ = tx.send(msg);
                    wake.wake();
                }
            },
        )?;
        Some(Self { _server: server })
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-calendar-<user>` for the
/// Calendar app (single-instance focus, "show this day" from the top bar, appearance changes).
pub struct CalendarIpcServer {
    _server: PipeServer,
}

impl CalendarIpcServer {
    pub fn start(tx: Sender<CalendarMessage>, wake: AppWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_calendar_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<CalendarMessage>,
        wake: AppWakeHandle,
    ) -> Option<Self> {
        let server = PipeServer::start("mako-calendar-ipc", pipe_name, move |line, _| {
            if let Ok(msg) = decode_line::<CalendarMessage>(line) {
                let _ = tx.send(msg);
                wake.wake();
            }
        })?;
        Some(Self { _server: server })
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-notes-<user>` for Mako Notes.
pub struct NotesIpcServer {
    _server: PipeServer,
}

impl NotesIpcServer {
    pub fn start(tx: Sender<NotesMessage>, wake: AppWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_notes_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<NotesMessage>,
        wake: AppWakeHandle,
    ) -> Option<Self> {
        let server = PipeServer::start("mako-notes-ipc", pipe_name, move |line, _| {
            if let Ok(msg) = decode_line::<NotesMessage>(line) {
                let _ = tx.send(msg);
                wake.wake();
            }
        })?;
        Some(Self { _server: server })
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-activity-<user>` for the
/// Activity Monitor app (single-instance focus, tab navigation, live appearance updates).
pub struct ActivityIpcServer {
    _server: PipeServer,
}

impl ActivityIpcServer {
    pub fn start(tx: Sender<ActivityMessage>, wake: AppWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_activity_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<ActivityMessage>,
        wake: AppWakeHandle,
    ) -> Option<Self> {
        let server = PipeServer::start("mako-activity-ipc", pipe_name, move |line, _| {
            if let Ok(msg) = decode_line::<ActivityMessage>(line) {
                let _ = tx.send(msg);
                wake.wake();
            }
        })?;
        Some(Self { _server: server })
    }
}

fn read_pipe_line(pipe: HANDLE) -> Option<String> {
    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return None;
    };
    let _guard = OwnedHandle(io_event);
    let mut acc = Vec::with_capacity(256);
    let mut chunk = [0u8; 512];

    while acc.len() < 64 * 1024 {
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        let mut read = 0u32;
        // SAFETY: Reads from valid overlapped pipe handle into stack buffer `chunk`.
        let ok = unsafe {
            ReadFile(
                pipe,
                Some(&mut chunk),
                Some(&mut read),
                Some(&mut overlapped),
            )
        };
        let n = match ok {
            Ok(()) => read as usize,
            Err(_) => {
                if unsafe { GetLastError() } == ERROR_IO_PENDING {
                    let mut transferred = 0u32;
                    if unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, true) }
                        .is_ok()
                    {
                        transferred as usize
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
        };
        if n == 0 {
            break;
        }
        acc.extend_from_slice(&chunk[..n]);
        if acc.contains(&b'\n') {
            break;
        }
    }

    if acc.is_empty() {
        return None;
    }
    let end = acc.iter().position(|&b| b == b'\n').unwrap_or(acc.len());
    String::from_utf8(acc[..end].to_vec()).ok()
}

fn write_pipe_bytes(pipe: HANDLE, bytes: &[u8]) {
    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return;
    };
    let _guard = OwnedHandle(io_event);
    let mut overlapped = OVERLAPPED {
        hEvent: io_event,
        ..Default::default()
    };
    let mut written = 0u32;
    // SAFETY: Writes `bytes` to valid overlapped pipe handle.
    let res = unsafe { WriteFile(pipe, Some(bytes), Some(&mut written), Some(&mut overlapped)) };
    if res.is_err() && unsafe { GetLastError() } == ERROR_IO_PENDING {
        let mut transferred = 0u32;
        let _ = unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, true) };
    }
}
