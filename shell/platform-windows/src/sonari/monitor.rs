//! What Sonari takes of the computer, for the Start Page: the memory and the processor time of
//! Sonari and of every engine process it started (the browser process, its renderers, its GPU
//! and utility processes), and how many there are. It is measured once a second, on a thread of
//! its own, and only while the Start Page shows it: the thread sleeps the rest of the time.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::app_window::AppWakeHandle;

/// One measure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Stats {
    /// Bytes of memory of their own (private), all the processes together.
    pub memory: u64,
    pub processes: usize,
    /// Of all the computer's processors, how much (0 to 100).
    pub cpu: f32,
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Option<Stats>>,
    on: AtomicBool,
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

    /// Measures while `on`; the thread is made the first time.
    pub(super) fn set_on(&mut self, on: bool) {
        if self.shared.on.swap(on, Ordering::SeqCst) == on {
            return;
        }
        if !on {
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

fn measure(shared: &Shared, wake: AppWakeHandle) {
    let mut before: HashMap<u32, u64> = HashMap::new();
    let mut when = Instant::now();
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
    loop {
        if !shared.on.load(Ordering::SeqCst) {
            // Asleep until the Start Page shows the measures again.
            before.clear();
            std::thread::park();
            when = Instant::now();
            continue;
        }
        let pids = ours();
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
        if let Ok(mut latest) = shared.latest.lock() {
            *latest = Some(Stats { memory, processes: pids.len(), cpu });
        }
        wake.wake();
        std::thread::park_timeout(Duration::from_secs(1));
    }
}

/// Sonari's process and every process it started, theirs too.
fn ours() -> Vec<u32> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    let mut parents: Vec<(u32, u32)> = Vec::new();
    // SAFETY: A process snapshot walked with a sized entry, then closed.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return vec![me];
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                parents.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    descendants(me, &parents)
}

/// `root` and all its children, theirs, and so on (`parents` are (process, parent) pairs).
fn descendants(root: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut found = vec![root];
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        for &(pid, of) in parents {
            if of == parent && pid != parent && !found.contains(&pid) {
                found.push(pid);
            }
        }
        at += 1;
    }
    found
}

/// A process's private memory and its processor time so far (100 ns steps).
fn of_process(pid: u32) -> Option<(u64, u64)> {
    // SAFETY: A handle opened for querying, read, then closed.
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let memory = K32GetProcessMemoryInfo(
            handle,
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .as_bool()
        .then_some(counters.PrivateUsage as u64);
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

    #[test]
    fn a_process_counts_its_children_and_theirs_not_its_neighbours() {
        let parents = [(10, 1), (20, 10), (21, 10), (30, 20), (40, 2), (10, 10)];
        let mut found = descendants(10, &parents);
        found.sort_unstable();
        assert_eq!(found, [10, 20, 21, 30]);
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
