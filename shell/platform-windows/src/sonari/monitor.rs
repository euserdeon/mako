//! What Sonari takes of the computer, for the Start Page: the memory and the processor time of
//! Sonari and of every engine process it started (the browser process, its renderers, its GPU
//! and utility processes), and how many there are; not of what was opened from it, a game or a
//! file that came. It is measured once a second, on a thread of
//! its own, and only while the Start Page shows it: the thread sleeps the rest of the time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::app_window::AppWakeHandle;

/// One measure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Stats {
    /// Bytes of memory of their own in RAM (the private working set Task Manager shows), all the
    /// processes together.
    pub memory: u64,
    pub processes: usize,
    /// Of all the computer's processors, how much (0 to 100).
    pub cpu: f32,
    /// How busy the computer's processors are, and how much of its memory is used (0 to 1).
    pub busy: f32,
    pub used: f32,
}

/// What is measured: Sonari's own processes, the whole computer.
const OWN: u8 = 1;
const COMPUTER: u8 = 2;

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Stats>>,
    on: AtomicU8,
    /// Its window is gone, and the thread with it.
    gone: AtomicBool,
}

pub(super) struct Monitor {
    shared: Arc<Shared>,
    thread: Option<std::thread::Thread>,
    wake: AppWakeHandle,
}

impl Monitor {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        Self { shared: Arc::default(), thread: None, wake }
    }

    /// Measures what Sonari takes while `own`, and the `computer`; the thread is made the first
    /// time.
    pub(super) fn set_on(&mut self, own: bool, computer: bool) {
        let on = if own { OWN } else { 0 } | if computer { COMPUTER } else { 0 };
        if self.shared.on.swap(on, Ordering::SeqCst) == on || on == 0 {
            return;
        }
        match &self.thread {
            Some(thread) => thread.unpark(),
            None => {
                let (shared, wake) = (self.shared.clone(), self.wake);
                self.thread = std::thread::Builder::new()
                    .name("sonari-monitor".into())
                    .spawn(move || measure(&shared, wake))
                    .ok()
                    .map(|handle| handle.thread().clone());
            }
        }
    }

    /// The newest measure, once.
    pub(super) fn take(&self) -> Option<Stats> {
        self.shared.latest.lock().ok()?.take()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shared.gone.store(true, Ordering::SeqCst);
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }
}

fn measure(shared: &Shared, wake: AppWakeHandle) {
    let mut before: HashMap<u32, u64> = HashMap::new();
    let mut idle_before: Option<(u64, u64)> = None;
    let mut when = Instant::now();
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
    while !shared.gone.load(Ordering::SeqCst) {
        let on = shared.on.load(Ordering::SeqCst);
        if on == 0 {
            // Asleep until the Start Page shows the measures again.
            before.clear();
            idle_before = None;
            std::thread::park();
            when = Instant::now();
            continue;
        }
        let pids = if on & OWN != 0 { ours() } else { Vec::new() };
        let mut memory = 0u64;
        let mut times: HashMap<u32, u64> = HashMap::new();
        for &pid in &pids {
            if let Some((private, time)) = of_process(pid) {
                memory += private;
                times.insert(pid, time);
            }
        }
        let elapsed = when.elapsed().as_secs_f32().max(0.001);
        when = Instant::now();
        let used: u64 = times.iter().map(|(pid, &t)| t.saturating_sub(*before.get(pid).unwrap_or(&t))).sum();
        // Processor time comes in 100 ns steps.
        let cpu = if before.is_empty() { 0.0 } else { (used as f32 / 1e7 / elapsed / cpus * 100.0).clamp(0.0, 100.0) };
        before = times;
        let (mut busy, mut used) = (0.0, 0.0);
        if on & COMPUTER != 0 {
            let times = crate::island::cpu_times();
            if let (Some((idle, all)), Some((idle_then, all_then))) = (times, idle_before) {
                busy = crate::island::share_busy(idle.saturating_sub(idle_then), all.saturating_sub(all_then));
            }
            // The first says nothing yet: another soon.
            let first = idle_before.is_none();
            idle_before = times;
            used = crate::island::memory_used().unwrap_or(0.0);
            if first {
                std::thread::park_timeout(Duration::from_millis(200));
                continue;
            }
        }
        if let Ok(mut latest) = shared.latest.lock() {
            *latest = Some(Stats { memory, processes: pids.len(), cpu, busy, used });
        }
        wake.wake();
        std::thread::park_timeout(Duration::from_secs(1));
    }
}

/// What the engine's processes are called: the one that runs it, its pages', its GPU's.
const ENGINE: &str = "msedgewebview2.exe";

/// A process as the system lists it.
struct Listed {
    pid: u32,
    parent: u32,
    engine: bool,
}

/// Sonari's process and its engine's.
fn ours() -> Vec<u32> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let mut listed: Vec<Listed> = Vec::new();
    // SAFETY: A process snapshot walked with a sized entry, then closed.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return vec![me];
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = entry.szExeFile.split(|&c| c == 0).next().unwrap_or_default();
                let engine = String::from_utf16_lossy(name).eq_ignore_ascii_case(ENGINE);
                listed.push(Listed { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID, engine });
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    with_engine(me, &listed, born)
}

/// `root` and the engine's processes among `listed` that it started, and those that they did. Any
/// other program opened from Sonari is not Sonari, nor is the engine that one may have. `born`
/// tells when a process began: one that is older than its parent had another, whose number was
/// given to a new process.
fn with_engine(root: u32, listed: &[Listed], born: impl Fn(u32) -> Option<u64>) -> Vec<u32> {
    let mut found = vec![(root, born(root).unwrap_or(0))];
    let mut at = 0;
    while at < found.len() {
        let (parent, since) = found[at];
        for process in listed.iter().filter(|p| p.engine && p.parent == parent) {
            if found.iter().any(|&(pid, _)| pid == process.pid) {
                continue;
            }
            if let Some(began) = born(process.pid).filter(|&began| began >= since) {
                found.push((process.pid, began));
            }
        }
        at += 1;
    }
    found.into_iter().map(|(pid, _)| pid).collect()
}

/// When a process began (100 ns steps); none when it is gone.
fn born(pid: u32) -> Option<u64> {
    // SAFETY: A handle opened for querying, read, then closed.
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut ended, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let read = GetProcessTimes(handle, &mut created, &mut ended, &mut kernel, &mut user);
        let _ = CloseHandle(handle);
        read.ok().map(|()| ticks(created))
    }
}

/// A process's private memory in RAM.
pub(super) fn memory_of(pid: u32) -> Option<u64> {
    of_process(pid).map(|(memory, _)| memory)
}

/// A process's private memory in RAM and its processor time so far (100 ns steps).
fn of_process(pid: u32) -> Option<(u64, u64)> {
    // SAFETY: A handle opened for querying, read, then closed.
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        let memory = K32GetProcessMemoryInfo(
            handle,
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        )
        .as_bool()
        .then_some(counters.PrivateWorkingSetSize as u64);
        let (mut created, mut ended, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let time = GetProcessTimes(handle, &mut created, &mut ended, &mut kernel, &mut user)
            .ok()
            .map(|_| ticks(kernel) + ticks(user));
        let _ = CloseHandle(handle);
        Some((memory?, time.unwrap_or(0)))
    }
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(listed: &[(u32, u32, bool)], born: &[(u32, u64)]) -> Vec<u32> {
        let listed: Vec<Listed> = listed.iter().map(|&(pid, parent, engine)| Listed { pid, parent, engine }).collect();
        let mut found = with_engine(10, &listed, |pid| born.iter().find(|(p, _)| *p == pid).map(|(_, at)| *at));
        found.sort_unstable();
        found
    }

    #[test]
    fn only_sonari_and_its_engine_are_counted() {
        // 20 runs the engine, 30 and 31 are its; 40 is a game opened from a page, with an engine
        // of its own (41); 50 a file's program, opened from Sonari; 60 another's engine.
        let listed = [
            (10, 1, false),
            (20, 10, true),
            (30, 20, true),
            (31, 20, true),
            (40, 20, false),
            (41, 40, true),
            (50, 10, false),
            (60, 2, true),
        ];
        let born: Vec<(u32, u64)> = listed.iter().map(|p| (p.0, u64::from(p.0))).collect();
        assert_eq!(counted(&listed, &born), [10, 20, 30, 31]);
    }

    #[test]
    fn a_process_whose_parents_number_was_given_to_sonari_is_not_its() {
        let listed = [(10, 1, false), (20, 10, true), (21, 10, true), (22, 20, true), (23, 20, true)];
        // 21 and 23 were there before the processes that have their parents' numbers now; 22 ended.
        assert_eq!(counted(&listed, &[(10, 100), (20, 101), (21, 50), (23, 100)]), [10, 20]);
    }

    #[test]
    fn a_program_started_from_here_is_not_counted() {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: nothing is seen of it.
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .expect("a program");
        let (ours, there) = (ours(), born(child.id()).is_some());
        let _ = child.kill();
        let _ = child.wait();
        assert!(there && !ours.contains(&child.id()));
    }

    #[test]
    fn this_process_measures_itself() {
        // SAFETY: GetCurrentProcessId has no preconditions.
        let me = unsafe { GetCurrentProcessId() };
        let (memory, _) = of_process(me).expect("its own process");
        assert!(memory > 0);
        assert!(ours().contains(&me));
    }
}
