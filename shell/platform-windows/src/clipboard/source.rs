//! Which app a copy came from.

use std::collections::HashMap;
use std::ffi::c_void;

use shell_core::{ClipApp, display_name_from_exe, normalize_app_id};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::DataExchange::GetClipboardOwner;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::PCWSTR;

use crate::tracker::{query_process_exe_path, to_wide_null, window_exe_path};
use crate::window_query::window_pid;

/// WebView2: what copies from the pages inside Sonari, WhatsApp and others.
const ENGINE: &str = "msedgewebview2.exe";

/// The app of the last copy: the one that has the clipboard, or the one in front when that is
/// nobody, or a part of Windows that copies for others.
pub(crate) fn source() -> Option<ClipApp> {
    // SAFETY: Ask which windows these are.
    let (owner, front) = unsafe { (GetClipboardOwner().ok(), GetForegroundWindow()) };
    let owner = owner.filter(|window| !window.is_invalid()).and_then(program_of);
    let front = Some(front).filter(|window| !window.is_invalid()).and_then(program_of);
    let path = choose(owner, front, &windows_folder())?;
    Some(ClipApp { name: name_of(&path), path })
}

/// The program of a window: for one of the engine's, the app that has the engine, if it is there.
fn program_of(window: HWND) -> Option<String> {
    let path = window_exe_path(window)?;
    if !is_engine(path.rsplit('\\').next().unwrap_or_default()) {
        return Some(path);
    }
    app_above(window_pid(window), &running(), began).and_then(query_process_exe_path)
}

fn is_engine(file: &str) -> bool {
    file.eq_ignore_ascii_case(ENGINE)
}

/// A process: the one that started it, and whether it is the engine's.
struct Running {
    parent: u32,
    engine: bool,
}

/// The app that has the engine's process `at`: the first above it that is not the engine.
/// `began` tells when a process began: a parent younger than its child only has the number of
/// the one that ended.
fn app_above(
    mut at: u32,
    running: &HashMap<u32, Running>,
    began: impl Fn(u32) -> Option<u64>,
) -> Option<u32> {
    const MOST: usize = 8;
    for _ in 0..MOST {
        let parent = running.get(&at)?.parent;
        let above = running.get(&parent)?;
        if began(parent)? > began(at)? {
            return None;
        }
        if !above.engine {
            return Some(parent);
        }
        at = parent;
    }
    None
}

/// Every process there is, by its number.
fn running() -> HashMap<u32, Running> {
    let mut found = HashMap::new();
    // SAFETY: A process snapshot walked with a sized entry, then closed.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let file = entry.szExeFile.split(|unit| *unit == 0).next().unwrap_or_default();
            let engine = is_engine(&String::from_utf16_lossy(file));
            found.insert(
                entry.th32ProcessID,
                Running { parent: entry.th32ParentProcessID, engine },
            );
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

/// When a process began, in steps of 100 ns.
fn began(pid: u32) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: A handle opened to ask, read, then closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let read = GetProcessTimes(process, created, ended, kernel, user);
        let _ = CloseHandle(process);
        read.ok()?;
    }
    Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_default().to_lowercase() + "\\system32\\"
}

fn choose(owner: Option<String>, front: Option<String>, windows: &str) -> Option<String> {
    match (owner, front) {
        (Some(owner), Some(front)) if owner.to_lowercase().starts_with(windows) => Some(front),
        (owner, front) => owner.or(front),
    }
}

/// What the app calls itself.
fn name_of(path: &str) -> String {
    let ours = normalize_app_id(path, "").starts_with("mako-");
    let own = if ours { None } else { described(path) };
    own.unwrap_or_else(|| display_name_from_exe(path, ""))
}

/// The description in the program's file, in the first language it has.
fn described(path: &str) -> Option<String> {
    const MOST: usize = 40;
    let path = to_wide_null(path);
    // SAFETY: The block has the size Windows asked for and outlives the pointers into it, and
    // each value is read up to the length given with it.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, block.as_mut_ptr().cast()).ok()?;
        let value = |name: &str| -> Option<(*const c_void, usize)> {
            let name = to_wide_null(name);
            let mut start = std::ptr::null_mut();
            let mut length = 0;
            let found = VerQueryValueW(
                block.as_ptr().cast(),
                PCWSTR(name.as_ptr()),
                &mut start,
                &mut length,
            );
            (found.as_bool() && !start.is_null() && length > 0)
                .then_some((start.cast_const(), length as usize))
        };
        let (languages, length) = value(r"\VarFileInfo\Translation")?;
        if length < 4 {
            return None;
        }
        let [language, page] = languages.cast::<[u16; 2]>().read_unaligned();
        let (text, length) =
            value(&format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"))?;
        let units = std::slice::from_raw_parts(text.cast::<u16>(), length);
        let end = units.iter().position(|unit| *unit == 0).unwrap_or(length);
        let name = String::from_utf16_lossy(&units[..end]).trim().to_string();
        (!name.is_empty() && name.chars().count() <= MOST).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_in_front_answers_for_what_windows_copies() {
        let windows = r"c:\windows\system32\";
        let some = |path: &str| Some(path.to_string());
        let choose = |owner, front| choose(owner, front, windows);
        assert_eq!(choose(some(r"C:\A\a.exe"), some(r"C:\B\b.exe")), some(r"C:\A\a.exe"));
        assert_eq!(choose(None, some(r"C:\B\b.exe")), some(r"C:\B\b.exe"));
        let host = r"C:\Windows\System32\svchost.exe";
        assert_eq!(choose(some(host), some(r"C:\B\b.exe")), some(r"C:\B\b.exe"));
        assert_eq!(choose(some(host), None), some(host));
        assert_eq!(choose(None, None), None);
    }

    #[test]
    fn a_copy_from_a_page_is_from_the_app_that_shows_it() {
        // 10 is Sonari, 20 its engine and 30 a page's; 40 is a game that a page opened, with an
        // engine of its own (41); 50's app ended and 51 has its number; 61 and 62 are in a ring.
        let running: HashMap<u32, Running> = [
            (1, 0, false),
            (10, 1, false),
            (20, 10, true),
            (30, 20, true),
            (40, 20, false),
            (41, 40, true),
            (50, 51, true),
            (51, 1, false),
            (52, 99, true),
            (61, 62, true),
            (62, 61, true),
        ]
        .into_iter()
        .map(|(pid, parent, engine)| (pid, Running { parent, engine }))
        .collect();
        let app = |pid| app_above(pid, &running, |pid| Some(u64::from(pid.min(60))));
        assert_eq!(app(20), Some(10));
        assert_eq!(app(30), Some(10));
        assert_eq!(app(41), Some(40));
        assert_eq!(app(50), None, "another program with the number of the one that ended");
        assert_eq!(app(52), None, "nobody has the parent's number");
        assert_eq!(app(61), None);
        assert_eq!(app_above(20, &running, |_| None), None);
    }

    #[test]
    fn who_started_a_program_is_found() {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: nothing is seen of it.
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .expect("a program");
        let app = app_above(child.id(), &running(), began);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(app, Some(std::process::id()));
    }

    #[test]
    #[ignore = "reads the programs that are open"]
    fn engines_on_this_pc() {
        let running = running();
        let mut seen: Vec<(String, String)> = running
            .iter()
            .filter(|(_, process)| process.engine)
            .map(|(pid, _)| {
                let path = app_above(*pid, &running, began).and_then(query_process_exe_path);
                let path = path.unwrap_or_default();
                (name_of(&path), path.rsplit('\\').next().unwrap_or_default().to_string())
            })
            .collect();
        seen.sort();
        seen.dedup();
        println!("{seen:?}");
        assert!(seen.iter().all(|(_, file)| !file.is_empty() && !is_engine(file)));
    }

    #[test]
    fn a_program_is_called_as_it_calls_itself() {
        assert_eq!(name_of(r"C:\Programs\Sonari\mako-sonari.exe"), "Sonari");
        let folder = windows_folder();
        assert!(described(&format!("{folder}cmd.exe")).is_some_and(|name| !name.contains(".exe")));
        assert!(described(r"C:\Invented\nothing.exe").is_none());
        assert_eq!(name_of(r"C:\Invented\nothing.exe"), "Nothing");
        assert_eq!(name_of(r"C:\Mako\mako-notes.exe"), "Notes");
    }
}
