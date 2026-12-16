//! Cross-app ecosystem bridge between Mako Shell (Spotlight, Menu Bar) and Mako Calendar.
//!
//! Keeps `calendar.json` single-writer safe:
//! 1. When `mako-calendar.exe` is running, commands go over `\\.\pipe\mako-calendar-<user>` so
//!    the Calendar app owns the write, updates its live UI, and notifies the Dock.
//! 2. When `mako-calendar.exe` is closed (verified without interfering with its single-instance
//!    lock), a cross-process write mutex serializes the atomic load-mutate-save on `calendar.json`
//!    and notifies the Dock (`FinderMessage::CalendarChanged`) so `AlertService` and the Menu Bar
//!    pick up the change at once.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shell_core::Language;
use shell_core::calendar::{
    CalendarData, Date, DateTime, ItemId, Runtime, TimeOfDay, store,
};
use shell_ipc::{
    CalendarMessage, FinderMessage, IpcError, default_calendar_pipe_name, default_dock_pipe_name,
    send_calendar_message, send_finder_message,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_ACCESS_RIGHTS, WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::calendar::default_calendar_data_path;
use crate::system_status::LocalClockNow;
use crate::tracker::to_wide_null;

/// Same kernel mutex name acquired by `mako-calendar.exe` for single-instance enforcement.
const CALENDAR_INSTANCE_MUTEX: &str = r"Local\MakoCalendar_SingleInstance_v1";
/// Dedicated cross-process mutex serializing `calendar.json` writes across shell & Calendar.
const CALENDAR_DATA_WRITE_MUTEX: &str = r"Local\MakoCalendar_DataWrite_v1";

/// Maximum time to wait for the cross-process `calendar.json` write lock.
const DATA_LOCK_TIMEOUT_MS: u32 = 2_000;
/// `SYNCHRONIZE` access right for probing whether `mako-calendar.exe` holds its instance mutex.
const MUTEX_SYNCHRONIZE: u32 = 0x0010_0000;

/// RAII cross-process lock guarding atomic reads/writes of `calendar.json`.
pub(crate) struct CalendarDataLock {
    handle: HANDLE,
    acquired: bool,
}

impl CalendarDataLock {
    pub(crate) fn acquire() -> Option<Self> {
        let wide = to_wide_null(CALENDAR_DATA_WRITE_MUTEX);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 mutex name.
        let handle = unsafe { CreateMutexW(crate::elevation::for_the_user(), false, PCWSTR(wide.as_ptr())) }.ok()?;
        // SAFETY: `handle` is a valid mutex handle owned by this function.
        let wait = unsafe { WaitForSingleObject(handle, DATA_LOCK_TIMEOUT_MS) };
        let acquired = wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED;
        if !acquired {
            // SAFETY: `handle` is valid and owned here.
            let _ = unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Self { handle, acquired })
    }
}

impl Drop for CalendarDataLock {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            if self.acquired {
                // SAFETY: We acquired ownership via `WaitForSingleObject`.
                let _ = unsafe { ReleaseMutex(self.handle) };
            }
            // SAFETY: `self.handle` is owned exclusively by this guard.
            let _ = unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Checks whether `mako-calendar.exe` is currently running without creating or disturbing its
/// single-instance mutex.
fn is_calendar_app_running() -> bool {
    let wide = to_wide_null(CALENDAR_INSTANCE_MUTEX);
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 mutex name.
    match unsafe {
        OpenMutexW(
            SYNCHRONIZATION_ACCESS_RIGHTS(MUTEX_SYNCHRONIZE),
            false,
            PCWSTR(wide.as_ptr()),
        )
    } {
        Ok(handle) => {
            // SAFETY: `handle` was opened by `OpenMutexW` and must be closed immediately.
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        Err(_) => false,
    }
}

/// Non-intrusive Calendar data mutation that can originate from Spotlight or the Menu Bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarCommand {
    StartTimer {
        duration_ms: u64,
        label: String,
    },
    PauseTimer {
        timer: ItemId,
    },
    ResumeTimer {
        timer: ItemId,
    },
    AddTimerTime {
        timer: ItemId,
        extra_ms: u64,
    },
    ResetTimer {
        timer: ItemId,
    },
    RemoveTimer {
        timer: ItemId,
    },
    CreateAlarm {
        time: TimeOfDay,
        label: String,
    },
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
}

impl CalendarCommand {
    /// Converts this command into the equivalent [`CalendarMessage`] for live IPC delivery.
    pub fn into_ipc_message(self) -> CalendarMessage {
        match self {
            Self::StartTimer { duration_ms, label } => {
                CalendarMessage::StartTimer { duration_ms, label }
            }
            Self::PauseTimer { timer } => CalendarMessage::PauseTimer { timer },
            Self::ResumeTimer { timer } => CalendarMessage::ResumeTimer { timer },
            Self::AddTimerTime { timer, extra_ms } => {
                CalendarMessage::AddTimerTime { timer, extra_ms }
            }
            Self::ResetTimer { timer } => CalendarMessage::ResetTimer { timer },
            Self::RemoveTimer { timer } => CalendarMessage::RemoveTimer { timer },
            Self::CreateAlarm { time, label } => CalendarMessage::CreateAlarm { time, label },
            Self::CreateEvent {
                title,
                start,
                duration_minutes,
            } => CalendarMessage::CreateEvent {
                title,
                start,
                duration_minutes,
            },
        }
    }

    /// Applies this command directly to `data` using the supplied clock snapshot.
    ///
    /// Returns `true` when `data` changed and should be saved.
    pub fn apply_to(
        self,
        data: &mut CalendarData,
        now: DateTime,
        now_ms: u64,
        lang: Language,
    ) -> bool {
        match self {
            Self::StartTimer { duration_ms, label } => {
                data.start_quick_timer(duration_ms, label, now_ms);
                true
            }
            Self::PauseTimer { timer } => data.pause_timer(timer, now_ms),
            Self::ResumeTimer { timer } => data.resume_timer(timer, now_ms),
            Self::AddTimerTime { timer, extra_ms } => data.add_timer_time(timer, extra_ms, now_ms),
            Self::ResetTimer { timer } => data.reset_timer(timer),
            Self::RemoveTimer { timer } => data.remove_timer(timer),
            Self::CreateAlarm { time, label } => {
                data.create_quick_alarm(time, label, now);
                true
            }
            Self::CreateEvent {
                title,
                start,
                duration_minutes,
            } => {
                if !start.date.is_valid() || title.trim().is_empty() {
                    return false;
                }
                data.create_quick_event(title, start, duration_minutes, lang);
                true
            }
        }
    }
}

/// Reads the current Calendar data and shell runtime non-destructively via `store::peek`.
pub fn load_calendar_snapshot() -> (CalendarData, Runtime) {
    let data_path = default_calendar_data_path();
    let runtime_path = data_path.with_file_name(store::RUNTIME_FILE);
    let data = store::peek::<CalendarData>(&data_path).unwrap_or_default();
    let runtime = store::peek::<Runtime>(&runtime_path).unwrap_or_default();
    (data, runtime)
}

fn current_local_datetime() -> DateTime {
    let clock = LocalClockNow::now();
    DateTime {
        date: Date::new(clock.year, clock.month, clock.day),
        time: TimeOfDay::new(clock.hour, clock.minute),
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn try_send_calendar_ipc(pipe: &str, msg: &CalendarMessage, attempts: usize) -> bool {
    for _ in 0..attempts {
        match send_calendar_message(pipe, msg) {
            Ok(()) => return true,
            Err(IpcError::Io { source, .. })
                if source.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) =>
            {
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(IpcError::Io { source, .. })
                if source.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
                    && is_calendar_app_running() =>
            {
                // `mako-calendar.exe` is starting up and hasn't bound its pipe yet.
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return false,
        }
    }
    false
}

fn notify_dock_calendar_changed() {
    let pipe = default_dock_pipe_name();
    for _ in 0..10 {
        match send_finder_message(&pipe, &FinderMessage::CalendarChanged) {
            Ok(()) => return,
            Err(IpcError::Io { source, .. })
                if matches!(
                    source.raw_os_error(),
                    Some(x) if x == ERROR_FILE_NOT_FOUND.0 as i32 || x == ERROR_PIPE_BUSY.0 as i32
                ) =>
            {
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(_) => return,
        }
    }
}

/// Applies `cmd` to `path` atomically under [`CalendarDataLock`], without touching IPC.
pub fn apply_calendar_command_to_file(
    path: &Path,
    cmd: CalendarCommand,
    now: DateTime,
    now_ms: u64,
    lang: Language,
) -> bool {
    let _lock = CalendarDataLock::acquire();
    let Ok(mut loaded) = store::load::<CalendarData>(path) else {
        return false;
    };
    if !cmd.apply_to(&mut loaded.value, now, now_ms, lang) {
        return false;
    }
    store::save(path, &loaded.value).is_ok()
}

/// Executes a [`CalendarCommand`] via live Calendar IPC if `mako-calendar.exe` is open, or
/// performs a synchronized offline write to `calendar.json` and notifies the Dock so
/// `AlertService` and the Menu Bar refresh immediately.
pub fn apply_calendar_command(cmd: CalendarCommand, lang: Language) -> bool {
    let pipe = default_calendar_pipe_name();
    let ipc_msg = cmd.clone().into_ipc_message();
    if try_send_calendar_ipc(&pipe, &ipc_msg, 12) {
        return true;
    }

    let _lock = CalendarDataLock::acquire();
    // Re-check once inside the write lock in case `mako-calendar.exe` started concurrently.
    if is_calendar_app_running() && try_send_calendar_ipc(&pipe, &ipc_msg, 20) {
        return true;
    }

    let path = default_calendar_data_path();
    let Ok(mut loaded) = store::load::<CalendarData>(&path) else {
        return false;
    };
    let now = current_local_datetime();
    let now_ms = current_unix_ms();
    if !cmd.apply_to(&mut loaded.value, now, now_ms, lang) {
        return false;
    }
    if store::save(&path, &loaded.value).is_err() {
        return false;
    }
    drop(_lock);
    notify_dock_calendar_changed();
    true
}

/// Runs [`apply_calendar_command`] on a short-lived background worker thread so UI threads
/// never block on pipe or file I/O.
pub fn spawn_calendar_command(cmd: CalendarCommand, lang: Language) {
    let _ = std::thread::Builder::new()
        .name("mako-ecosystem-calendar".into())
        .spawn(move || {
            let _ = apply_calendar_command(cmd, lang);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::{active_timers, upcoming_events};
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("mako-ecosystem-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn offline_calendar_commands_round_trip_through_calendar_json() {
        let dir = TempDir::new("offline-bridge");
        let path = dir.0.join(store::DATA_FILE);
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 5_000_000;

        // 1. Start a timer offline.
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::StartTimer {
                duration_ms: 300_000,
                label: "Coffee".into(),
            },
            now,
            now_ms,
            Language::EnUs,
        ));
        let data: CalendarData = store::peek(&path).unwrap();
        let live = active_timers(&data, &Runtime::default(), now_ms + 1_000);
        assert_eq!(live.len(), 1);
        let timer_id = live[0].id;
        assert_eq!(live[0].label, "Coffee");
        assert!(live[0].is_running());

        // 2. Extend by +1 min, then pause, then resume, then reset, then remove.
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::AddTimerTime {
                timer: timer_id,
                extra_ms: 60_000,
            },
            now,
            now_ms + 10_000,
            Language::EnUs,
        ));
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::PauseTimer { timer: timer_id },
            now,
            now_ms + 10_000,
            Language::EnUs,
        ));
        let paused: CalendarData = store::peek(&path).unwrap();
        assert_eq!(paused.timer(timer_id).unwrap().remaining_ms(now_ms + 20_000), 350_000);

        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::ResumeTimer { timer: timer_id },
            now,
            now_ms + 20_000,
            Language::EnUs,
        ));
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::ResetTimer { timer: timer_id },
            now,
            now_ms + 25_000,
            Language::EnUs,
        ));
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::RemoveTimer { timer: timer_id },
            now,
            now_ms + 30_000,
            Language::EnUs,
        ));
        let after_remove: CalendarData = store::peek(&path).unwrap();
        assert!(after_remove.timers.is_empty());

        // 3. Create alarm & event offline.
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::CreateAlarm {
                time: TimeOfDay::new(7, 30),
                label: "Wake".into(),
            },
            now,
            now_ms,
            Language::PtBr,
        ));
        assert!(apply_calendar_command_to_file(
            &path,
            CalendarCommand::CreateEvent {
                title: "Daily".into(),
                start: now.date.at(11, 0),
                duration_minutes: 30,
            },
            now,
            now_ms,
            Language::PtBr,
        ));
        let final_data: CalendarData = store::peek(&path).unwrap();
        assert_eq!(final_data.alarms.len(), 1);
        let upcoming = upcoming_events(&final_data, now, 1, 5);
        assert_eq!(upcoming.len(), 1);
        assert_eq!(upcoming[0].title, "Daily");
        assert_eq!(upcoming[0].minutes_until_start, 60);
    }
}
