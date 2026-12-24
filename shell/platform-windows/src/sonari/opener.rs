//! What Sonari asks Windows to do with a file or a link to an app: open it, show it in its folder,
//! give its icon. Windows looks a downloaded program over first (SmartScreen, the antivirus), may
//! ask the person about it, and waits for it to start, which can take many seconds; so none of it
//! runs on the windows' thread, where it would hold all of Sonari up.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, Prefix};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use shell_core::IconBitmap;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::app_window::AppWakeHandle;

/// How many of these are going on, for the program not to end under one.
static GOING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Going;

impl Going {
    fn start() -> Self {
        *GOING.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        *GOING.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        GOING.1.notify_all();
    }
}

/// Whether `path` is on another computer: one that does not answer would hold up whoever looks at
/// the file for many seconds.
pub(super) fn is_far(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}

/// Runs `work` on a thread of its own, one the shell can work on.
fn aside(work: impl FnOnce() + Send + 'static) {
    let going = Going::start();
    let _ = std::thread::Builder::new().name("sonari-open".into()).spawn(move || {
        let _going = going;
        // SAFETY: This thread is new and has no apartment yet.
        let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
        work();
        if ready {
            // SAFETY: Matches the call above, on the same thread.
            unsafe { CoUninitialize() };
        }
    });
}

/// Hands `target` (a file, or a link) to the program Windows opens it with (a `mailto:` to the
/// mail app).
pub(super) fn open(target: &str) {
    let target = HSTRING::from(target);
    aside(move || {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread ends right after: the shell is to be done with it by then.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(target.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // No window of ours owns what Windows asks: it would hold that window up again.
        // SAFETY: `target` outlives the call.
        let _ = unsafe { ShellExecuteExW(&raw mut info) };
    });
}

/// Opens the folder `path` is in, with it selected.
pub(super) fn show(path: &str) {
    let what = format!("/select,{path}");
    aside(move || {
        let _ = std::process::Command::new("explorer.exe").arg(what).spawn();
    });
}

/// The last window is gone: what was asked just before (the app a page opens, and Sonari closed at
/// once) still gets done, for `most` at most.
pub(super) fn finish(most: Duration) {
    let going = GOING.0.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = GOING.1.wait_timeout_while(going, most, |going| *going > 0);
}

/// The files' and programs' own icons, each read once.
pub(super) struct FileIcons {
    got: HashMap<String, IconBitmap>,
    asked: HashSet<String>,
    tx: Sender<(String, IconBitmap)>,
    rx: Receiver<(String, IconBitmap)>,
    wake: AppWakeHandle,
}

impl FileIcons {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        let (tx, rx) = channel();
        Self { got: HashMap::new(), asked: HashSet::new(), tx, rx, wake }
    }

    /// The window is another one now.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
    }

    pub(super) fn get(&self, path: &str) -> Option<&IconBitmap> {
        self.got.get(path)
    }

    /// Whether it is still being read.
    pub(super) fn is_coming(&self, path: &str) -> bool {
        self.asked.contains(path)
    }

    /// Has the icons of `paths` not known yet read, `side` pixels wide.
    pub(super) fn ask(&mut self, paths: impl IntoIterator<Item = String>, side: u32) {
        let new: Vec<String> = paths
            .into_iter()
            .filter(|path| !self.got.contains_key(path) && self.asked.insert(path.clone()))
            .collect();
        if new.is_empty() {
            return;
        }
        let (tx, wake) = (self.tx.clone(), self.wake);
        aside(move || {
            for path in new {
                let icon = crate::icons::extract_path_icon_bitmap(Path::new(&path), false, side);
                if tx.send((path, icon)).is_err() {
                    break;
                }
                wake.wake();
            }
        });
    }

    /// Takes in what was read since; whether there was anything.
    pub(super) fn arrived(&mut self) -> bool {
        let mut any = false;
        while let Ok((path, icon)) = self.rx.try_recv() {
            self.asked.remove(&path);
            // One that has none is kept too, not to be read again on every frame.
            self.got.insert(path, icon);
            any = true;
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_slow_program_holds_nothing_up_and_is_waited_for_at_the_end() {
        let (tx, rx) = channel();
        let from = Instant::now();
        aside(move || {
            std::thread::sleep(Duration::from_millis(400));
            let _ = tx.send(());
        });
        assert!(from.elapsed() < Duration::from_millis(200), "the windows go on at once");
        finish(Duration::from_millis(20));
        assert!(rx.try_recv().is_err(), "no longer than it may");
        finish(Duration::from_secs(20));
        assert!(rx.try_recv().is_ok(), "done before the program ends");
    }

    #[test]
    fn a_file_of_another_computer_is_told_from_one_here() {
        assert!(is_far(Path::new(r"\\server\share\a.pdf")) && is_far(Path::new(r"\\?\UNC\server\share\a.pdf")));
        assert!(!is_far(Path::new(r"C:\Users\me\a.pdf")) && !is_far(Path::new(r"\\?\C:\a.pdf")) && !is_far(Path::new("a.pdf")));
    }

    #[test]
    fn an_icon_is_read_once_on_a_thread() {
        let mut icons = FileIcons::new(AppWakeHandle::noop_for_test());
        let path = std::env::temp_dir().join("sonari-no-such-file.txt").to_string_lossy().into_owned();
        icons.ask([path.clone(), path.clone()], 32);
        assert!(icons.is_coming(&path) && icons.get(&path).is_none());
        let until = Instant::now() + Duration::from_secs(20);
        while !icons.arrived() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!icons.is_coming(&path) && icons.get(&path).is_some());
        icons.ask([path.clone()], 32);
        assert!(!icons.is_coming(&path), "known already");
    }
}
