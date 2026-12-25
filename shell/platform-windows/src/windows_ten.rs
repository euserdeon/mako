//! Windows 10, where Sonari is an experiment: what the glass asks of Windows 11 alone, asked there
//! in the older way or done without, and a report of how far it got.
//!
//! On Windows 11 each of these asks for just what was asked before there was a Windows 10 to mind.

use std::collections::HashSet;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Graphics::Capture::GraphicsCaptureSession;
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{BOOL, Error, Result, s, w};

use crate::probe_dwm_visual::{capture_log, current_windows_build_key};

/// The first build of Windows 11.
const ELEVEN: u32 = 22000;
/// Built to be tried on Windows 11 as if it were Windows 10: what that one lacks fails. Never set
/// for a program that is given to anybody.
const TRIAL: bool = option_env!("MAKO_AS_WINDOWS_TEN").is_some();

/// Whether this is Windows 10.
pub(crate) fn here() -> bool {
    begun().is_some()
}

/// When this program first asked whether this is Windows 10, before it had any window; `None` when it
/// is not.
fn begun() -> Option<u128> {
    static BEGUN: OnceLock<Option<u128>> = OnceLock::new();
    *BEGUN.get_or_init(|| (TRIAL || is_ten(&current_windows_build_key())).then(now))
}

/// Whether `key` (`<build>.<revision>`) is of a Windows before 11. One that cannot be read is taken
/// for the newest.
fn is_ten(key: &str) -> bool {
    key.split('.').next().and_then(|build| build.parse::<u32>().ok()).is_some_and(|build| build < ELEVEN)
}

/// Asks for the capture of a visual to go without a border. Windows 10 cannot be asked: it draws one
/// around the windows and the displays it captures, and a visual is neither.
pub(crate) fn without_border(session: &GraphicsCaptureSession) -> Result<()> {
    if here() { Ok(()) } else { session.SetIsBorderRequired(false) }
}

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    colour: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionAttribute {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}

type SetWindowCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionAttribute) -> BOOL;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_HOSTBACKDROP: u32 = 5;

/// Lets the composition of `hwnd`, a window of this thread's own, read what is behind it. Windows 11
/// has an attribute for that; Windows 10 is asked in the way it had before.
pub(crate) fn let_behind_through(hwnd: HWND) -> Result<()> {
    if !here() {
        let enabled = 1i32;
        // SAFETY: Sets one number about a window of this thread's own.
        return unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enabled).cast(),
                std::mem::size_of_val(&enabled) as u32,
            )
        };
    }
    // Refused, the glass has its colour alone, but the page and the panels still have where to go:
    // without a composition there is no place for them.
    match ask_for_behind(hwnd) {
        Ok(()) => capture_log("windows_ten: what is behind the window: given"),
        Err(error) => capture_log(&format!("windows_ten: what is behind the window: {error}")),
    }
    Ok(())
}

fn ask_for_behind(hwnd: HWND) -> Result<()> {
    // SAFETY: The function is looked up by its name in a library that stays loaded, and has had this
    // signature since Windows 7.
    let set = unsafe {
        let user32 = LoadLibraryW(w!("user32.dll"))?;
        let found = GetProcAddress(user32, s!("SetWindowCompositionAttribute")).ok_or_else(|| Error::from(E_NOTIMPL))?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, SetWindowCompositionAttribute>(found)
    };
    let mut policy = AccentPolicy { state: ACCENT_ENABLE_HOSTBACKDROP, flags: 0, colour: 0, animation: 0 };
    let mut asked = CompositionAttribute {
        attribute: WCA_ACCENT_POLICY,
        data: (&raw mut policy).cast(),
        size: std::mem::size_of::<AccentPolicy>(),
    };
    // SAFETY: A window of this thread's own, and what is asked lives until it answers.
    if unsafe { set(hwnd, &raw mut asked) }.as_bool() { Ok(()) } else { Err(Error::from(E_FAIL)) }
}

/// Where the report is, as it can be typed in Windows' Run box.
pub(crate) const REPORT: &str = r"%APPDATA%\MakoShell\sonari-windows-10.txt";

/// The lines of the capture's log that tell how the glass did. The others stay out of the report.
const TELLING: [&str; 6] = ["windows_ten: ", "capture_select: ", "sonari panel: ", "sonari_panel: ", "glass_check: ", "no visual "];
/// How many of them, the newest.
const MOST_LINES: usize = 60;

/// How Sonari did on this Windows 10, for who tries it to send. It has the build of Windows, the
/// graphics card and what became of the glass: nothing of the sites, the tabs or the person.
pub(crate) struct Report {
    version: String,
    since: u128,
    /// Whether the window got a composition of its own.
    composed: bool,
}

impl Report {
    pub(crate) fn new(version: &str, composed: bool) -> Self {
        Self { version: version.to_string(), since: begun().unwrap_or_default(), composed }
    }

    /// Whether this version has left none here before.
    pub(crate) fn is_first(&self) -> bool {
        let before = path().and_then(|path| std::fs::read_to_string(path).ok());
        before.is_none_or(|text| text.lines().next() != Some(self.head().as_str()))
    }

    fn head(&self) -> String {
        format!("Sonari {} on Windows 10 (experimental)", self.version)
    }

    /// Writes it. `glass` is whether the glass passed the check, and why.
    pub(crate) fn write(&self, glass: (bool, String)) {
        let Some(path) = path() else {
            return;
        };
        let log = in_folder("APPDATA", "capture.log").and_then(|path| std::fs::read(path).ok());
        let check = in_folder("LOCALAPPDATA", "probe-dwm-visual.log").and_then(|path| std::fs::read(path).ok());
        let read = |bytes: Option<Vec<u8>>| bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        let text = self.text(&current_windows_build_key(), &cards(), &glass, &read(log), &read(check));
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(path, text);
    }

    fn text(&self, build: &str, cards: &[String], glass: &(bool, String), log: &str, check: &str) -> String {
        let mut out = self.head();
        let yes = |is: bool| if is { "yes" } else { "no" };
        let _ = write!(
            out,
            "\n\nwindows build: {build}\ngraphics: {}\nwindow composed: {}\nreal glass: {} ({})\ncapture border: left as it is, Windows 10 cannot be asked\n",
            cards.join(" | "),
            yes(self.composed),
            yes(glass.0),
            glass.1,
        );
        out.push_str("\n-- the window and the panels --\n");
        let lines = telling(log, self.since);
        for line in &lines[lines.len().saturating_sub(MOST_LINES)..] {
            let _ = writeln!(out, "{line}");
        }
        out.push_str("\n-- the check of the glass --\n");
        out.push_str(check);
        out
    }
}

/// The lines of `log` that tell of the glass, written `since` then, without their times.
fn telling(log: &str, since: u128) -> Vec<&str> {
    log.lines()
        .filter_map(|line| {
            let (at, said) = line.strip_prefix('[')?.split_once("] ")?;
            let at: u128 = at.parse().ok()?;
            (at >= since && TELLING.iter().any(|start| said.starts_with(start))).then_some(said)
        })
        .collect()
}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis())
}

fn in_folder(base: &str, file: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(base)?).join("MakoShell").join(file))
}

fn path() -> Option<PathBuf> {
    in_folder("APPDATA", "sonari-windows-10.txt")
}

/// The graphics cards there are, by name, each once.
fn cards() -> Vec<String> {
    // SAFETY: Asks for the list of cards, and only reads it.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut names: Vec<String> = (0..)
        // SAFETY: As above; past the last one it fails.
        .map_while(|n| unsafe { factory.EnumAdapters1(n) }.ok())
        .filter_map(|card| {
            // SAFETY: As above.
            let about = unsafe { card.GetDesc1() }.ok()?;
            let name = String::from_utf16_lossy(&about.Description);
            Some(name.trim_end_matches('\0').to_string())
        })
        .collect();
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_ten_is_told_from_eleven_by_its_build() {
        assert!(is_ten("19041.1") && is_ten("19045.6456") && is_ten("21999.9"));
        assert!(!is_ten("22000.194") && !is_ten("26300.1"));
        assert!(!is_ten("unknown.0") && !is_ten(""), "taken for the newest");
    }

    #[test]
    fn a_window_that_is_not_there_gives_nothing_of_what_is_behind_it() {
        assert!(here() || let_behind_through(HWND::default()).is_err());
        assert!(ask_for_behind(HWND::default()).is_err(), "nor in the older way");
    }

    #[test]
    fn the_report_has_the_glass_and_nothing_else_of_the_log() {
        let log = "[5] windows_ten: old\n\
                   [20] windows_ten: what is behind the window: given\n\
                   [21] opened https://example.com/private\n\
                   [22] sonari panel: NoCapture: drawn over the system's blur\n\
                   no time at all\n";
        assert_eq!(
            telling(log, 10),
            ["windows_ten: what is behind the window: given", "sonari panel: NoCapture: drawn over the system's blur"],
        );
        let report = Report { version: "1.0.4".into(), since: 10, composed: true };
        let text = report.text("19045.1", &["Card".into()], &(false, "why".into()), log, "VERDICT: FAIL\n");
        assert!(text.starts_with("Sonari 1.0.4 on Windows 10 (experimental)\n"));
        for part in ["19045.1", "graphics: Card", "window composed: yes", "real glass: no (why)", "VERDICT: FAIL"] {
            assert!(text.contains(part), "{part}");
        }
        assert!(!text.contains("example.com"));
    }

    #[test]
    fn a_long_log_leaves_only_its_newest_lines() {
        let log: String = (0..200).map(|n| format!("[{n}] windows_ten: line {n}\n")).collect();
        let report = Report { version: String::new(), since: 0, composed: false };
        let text = report.text("", &[], &(true, String::new()), &log, "");
        assert!(text.contains("line 199\n") && text.contains("line 140\n") && !text.contains("line 139\n"));
    }
}
