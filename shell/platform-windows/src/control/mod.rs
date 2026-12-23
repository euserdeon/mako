//! What `mako-ctl` asks of the running shell (`shell_ipc::control`): the pipe it comes through, and
//! what the shell says of itself.
//!
//! Off unless the user turns it on (`Settings → General`): with it off there is no pipe. A shell
//! that is an administrator also asks them itself (`consent`), as any program can flip a switch in
//! the user's settings.
//!
//! What only reads is answered on the pipe's thread, so that a shell that is stuck can still say
//! so. The rest is handed to the Dock's thread, one command at a time.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, SyncSender, sync_channel};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_core::ScreenRect;
use shell_ipc::control::{
    ControlCommand, ControlReply, ControlStatus, DockHold, DockState, Refusal, SwitcherStep,
    ThreadTime,
};
use windows::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FILETIME, HLOCAL, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetThreadDescription, GetThreadTimes, OpenProcess, OpenThread, PROCESS_SYNCHRONIZE,
    THREAD_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};

use crate::dock_launch_log::{trace_for, trace_left};
use crate::elevation::{Owned, is_elevated};
use crate::msg_wait::{end_process_after, join_answering_messages};
use crate::probe_dwm_visual::capture_log;
use crate::window::DockWakeHandle;

pub mod consent;
pub(crate) mod pipe;
#[cfg(test)]
pub(crate) mod tests;

use pipe::{Listener, Stop, Turn};

/// How long the Dock's thread has to take a command.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// A shell told to quit whose thread does not even take the command is ended after this.
const STUCK_EXIT: Duration = Duration::from_secs(5);
/// How long the Dock stays shown or hidden for a tool that never says to let it go.
const HOLD_FOR: Duration = Duration::from_secs(60);
/// When a Dock that was too busy to be put back is asked again.
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// How long the switcher stays open for a tool: with no key held, no key lets it go.
const SWITCHER_FOR: Duration = Duration::from_secs(10);

// ---- What the shell says of itself -------------------------------------------------------------

struct Program {
    exe: PathBuf,
    made: Option<SystemTime>,
    began: Instant,
}

static PROGRAM: OnceLock<Program> = OnceLock::new();

/// Notes which file this program is, before another takes its place.
pub fn program_began() {
    PROGRAM.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        Program { made: made(&exe), exe, began: Instant::now() }
    });
}

fn made(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|file| file.modified()).ok()
}

struct State {
    docks: Vec<(u64, DockState, Instant)>,
    dock_frames: Option<String>,
    window_frames: Option<String>,
}

static STATE: Mutex<State> =
    Mutex::new(State { docks: Vec::new(), dock_frames: None, window_frames: None });

/// Mission Control is open.
pub(crate) static MISSION_CONTROL: AtomicBool = AtomicBool::new(false);
/// The window switcher is open.
pub(crate) static SWITCHER: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One Dock's word on how it is, taken back as it goes.
pub struct DockWord(u64);

impl DockWord {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn say(&self, now: DockState) {
        let mut state = state();
        match state.docks.iter_mut().find(|(id, ..)| *id == self.0) {
            Some(dock) => (dock.1, dock.2) = (now, Instant::now()),
            None => state.docks.push((self.0, now, Instant::now())),
        }
    }
}

impl Default for DockWord {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DockWord {
    fn drop(&mut self) {
        state().docks.retain(|(id, ..)| *id != self.0);
    }
}

/// The frames of a Dock's motion, as the log has them.
pub fn note_dock_frames(line: &str) {
    state().dock_frames = Some(line.to_string());
}

/// The frames of a window's motion, as the log has them.
pub(crate) fn note_window_frames(line: &str) {
    state().window_frames = Some(line.to_string());
}

/// The Docks, the main one first and the others from left to right.
fn docks() -> Vec<DockState> {
    let mut docks: Vec<DockState> = state()
        .docks
        .iter()
        .map(|(_, dock, heard)| DockState { silent_ms: millis(heard.elapsed()), ..*dock })
        .collect();
    docks.sort_by_key(|dock| (!dock.main, dock.display.x, dock.display.y));
    docks
}

/// The display `place` names, by its place in `ControlStatus::docks`.
pub fn display_at(place: u8) -> Option<ScreenRect> {
    docks().get(usize::from(place)).map(|dock| dock.display)
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

fn status() -> ControlStatus {
    program_began();
    let program = PROGRAM.get();
    let exe = program.map(|program| program.exe.clone()).unwrap_or_default();
    let began_as = program.and_then(|program| program.made);
    let docks = docks();
    let state = state();
    ControlStatus {
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: std::process::id(),
        exe_made_ms: began_as
            .and_then(|made| made.duration_since(UNIX_EPOCH).ok())
            .map_or(0, millis),
        exe_replaced: made(&exe) != began_as,
        exe: exe.to_string_lossy().into_owned(),
        elevated: is_elevated(),
        uptime_ms: program.map_or(0, |program| millis(program.began.elapsed())),
        docks,
        mission_control: MISSION_CONTROL.load(Ordering::Relaxed),
        launcher: crate::launcher::launcher_open(),
        switcher: SWITCHER.load(Ordering::Relaxed),
        trace_ms: millis(trace_left()),
        dock_frames: state.dock_frames.clone(),
        window_frames: state.window_frames.clone(),
    }
}

/// This process's threads, the busiest first.
fn threads() -> Vec<ThreadTime> {
    // SAFETY: A list of threads, closed as it goes.
    let Ok(list) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return Vec::new();
    };
    let list = Owned(list);
    let mut entry =
        THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    let mut found = Vec::new();
    // SAFETY: `entry` is of the size it says.
    let mut more = unsafe { Thread32First(list.0, &raw mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == std::process::id() {
            found.extend(thread_time(entry.th32ThreadID));
        }
        // SAFETY: As above.
        more = unsafe { Thread32Next(list.0, &raw mut entry) }.is_ok();
    }
    found.sort_by_key(|thread| std::cmp::Reverse(thread.cpu_ms));
    found
}

fn thread_time(id: u32) -> Option<ThreadTime> {
    // SAFETY: A thread of ours, only read; the handle is closed as it goes.
    let thread = Owned(unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) }.ok()?);
    let mut times = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut times;
    // SAFETY: Four times to write to.
    unsafe { GetThreadTimes(thread.0, made, ended, kernel, user) }.ok()?;
    // In tenths of a microsecond.
    let spent =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    // SAFETY: The name is an allocation of Windows', copied and freed.
    let name = unsafe {
        GetThreadDescription(thread.0).ok().map(|name| {
            let said = name.to_string().unwrap_or_default();
            LocalFree(Some(HLOCAL(name.0.cast())));
            said
        })
    };
    Some(ThreadTime {
        id,
        name: name.unwrap_or_default(),
        cpu_ms: (spent(times[2]) + spent(times[3])) / 10_000,
    })
}

// ---- What is asked of it -----------------------------------------------------------------------

/// A command for the Dock's thread, which answers it.
pub struct ControlRequest {
    pub command: ControlCommand,
    until: Instant,
    reply: SyncSender<ControlReply>,
}

impl ControlRequest {
    /// Who asked was told nothing came of it: doing it now would surprise them. Quitting still
    /// holds, as the process ends either way.
    pub fn is_late(&self) -> bool {
        Instant::now() >= self.until && self.command != ControlCommand::Quit {}
    }

    /// Before the command is done, when that is to quit: who asked is told while there still is
    /// someone to tell them.
    pub fn answer(&self, reply: ControlReply) {
        let _ = self.reply.try_send(reply);
    }
}

/// Answers `mako-ctl` until it is dropped.
pub struct ControlServer {
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

impl ControlServer {
    /// `None` where the pipe cannot be made as it has to be: then there is none.
    pub fn start(requests: Sender<ControlRequest>, wake: DockWakeHandle) -> Option<Self> {
        program_began();
        let hear = move |command| {
            hear(command, ANSWER_WITHIN, |request| {
                let sent = requests.send(request).is_ok();
                wake.wake();
                sent
            })
        };
        Self::listen(&pipe_name(), hear, capture_log)
    }

    /// Hears commands on a pipe of any name and logs none, for tests of what is on the other end
    /// of it.
    #[doc(hidden)]
    pub fn start_on_pipe(
        name: &str,
        hear: impl FnMut(ControlCommand) -> ControlReply + Send + 'static,
    ) -> Option<Self> {
        Self::listen(name, hear, |_| {})
    }

    fn listen(
        name: &str,
        hear: impl FnMut(ControlCommand) -> ControlReply + Send + 'static,
        log: fn(&str),
    ) -> Option<Self> {
        let stop = Stop::new()?;
        let listener = Listener::create(name, &stop, log)?;
        let thread = std::thread::Builder::new()
            .name("mako-control".into())
            .spawn(move || serve(listener, hear, log))
            .ok()?;
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            join_answering_messages(thread, Instant::now() + Duration::from_secs(2));
        }
    }
}

/// Answers `command`, handing over with `ask` what is for the Dock's thread.
fn hear(
    command: ControlCommand,
    patience: Duration,
    ask: impl FnOnce(ControlRequest) -> bool,
) -> ControlReply {
    match command {
        ControlCommand::Status {} => ControlReply::Status(Box::new(status())),
        ControlCommand::Threads {} => ControlReply::Threads { threads: threads() },
        ControlCommand::Trace { seconds } => {
            trace_for(Duration::from_secs(seconds.into()));
            ControlReply::Done
        }
        command => {
            let (reply, answer) = sync_channel(1);
            if !ask(ControlRequest { command, until: Instant::now() + patience, reply }) {
                return ControlReply::Refused { why: Refusal::Unavailable };
            }
            match answer.recv_timeout(patience) {
                Ok(reply) => reply,
                // Quitting is what a shell that is stuck is asked for.
                Err(_) if command == ControlCommand::Quit {} => {
                    end_process_after(STUCK_EXIT);
                    ControlReply::Done
                }
                Err(_) => ControlReply::Refused { why: Refusal::Busy },
            }
        }
    }
}

fn serve(
    mut listener: Listener<ControlCommand>,
    mut hear: impl FnMut(ControlCommand) -> ControlReply,
    log: fn(&str),
) {
    let mut later = Later::default();
    loop {
        match listener.next(later.first()) {
            Turn::Stop => return,
            Turn::Nobody => {}
            Turn::Refused(why) => {
                log(&format!("control: refused, {why:?}"));
                listener.answer(&ControlReply::Refused { why });
            }
            Turn::Asked(command) => {
                let reply = hear(command);
                if reply == ControlReply::Done {
                    later.note(command, Instant::now());
                }
                if !matches!(command, ControlCommand::Status {} | ControlCommand::Threads {}) {
                    log(&format!("control: {command:?}: {reply:?}"));
                }
                listener.answer(&reply);
            }
        }
        for command in later.due(Instant::now()) {
            let reply = hear(command);
            log(&format!("control: {command:?}, as no tool said it: {reply:?}"));
            if reply == (ControlReply::Refused { why: Refusal::Busy }) {
                later.again(command, Instant::now());
            }
        }
    }
}

/// What puts the shell back as it was when a tool goes without doing it.
#[derive(Default)]
struct Later(Vec<(Instant, ControlCommand)>);

impl Later {
    /// `command` was done at `now`.
    fn note(&mut self, command: ControlCommand, now: Instant) {
        let (undo, after) = match command {
            ControlCommand::Dock { hold } => (
                ControlCommand::Dock { hold: DockHold::Auto },
                (hold != DockHold::Auto).then_some(HOLD_FOR),
            ),
            ControlCommand::Switcher { step, .. } => (
                ControlCommand::Switcher { step: SwitcherStep::Close, display: None },
                (!matches!(step, SwitcherStep::Pick | SwitcherStep::Close)).then_some(SWITCHER_FOR),
            ),
            _ => return,
        };
        self.0.retain(|(_, waiting)| *waiting != undo);
        self.0.extend(after.map(|after| (now + after, undo)));
    }

    /// `command` was due, and the Dock had no time for it at `now`.
    fn again(&mut self, command: ControlCommand, now: Instant) {
        self.0.push((now + AGAIN_AFTER, command));
    }

    fn first(&self) -> Option<Instant> {
        self.0.iter().map(|(at, _)| *at).min()
    }

    fn due(&mut self, now: Instant) -> Vec<ControlCommand> {
        let (due, later) = self.0.drain(..).partition(|(at, _)| *at <= now);
        self.0 = later;
        let due: Vec<(Instant, ControlCommand)> = due;
        due.into_iter().map(|(_, command)| command).collect()
    }
}

// ---- The other end -----------------------------------------------------------------------------

/// The pipe of the shell in this session of Windows.
pub fn pipe_name() -> String {
    let mut session = 0;
    // SAFETY: Writes the session of this process to a local.
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &raw mut session) };
    shell_ipc::control::control_pipe_name(session)
}

/// Waits for the process `pid` to end. `false` if it still runs after `patience`.
pub fn wait_for_exit(pid: u32, patience: Duration) -> bool {
    // SAFETY: Only waited for; closed as it goes.
    match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(process) => {
            let process = Owned(process);
            let patience = u32::try_from(patience.as_millis()).unwrap_or(u32::MAX - 1);
            // SAFETY: The handle is owned here.
            unsafe { WaitForSingleObject(process.0, patience) == WAIT_OBJECT_0 }
        }
        // There is no such process any more.
        Err(error) => error.code() == ERROR_INVALID_PARAMETER.to_hresult(),
    }
}
