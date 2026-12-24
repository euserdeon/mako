//! Mako's own look, followed while Sonari is open. The glass, the accent and what else is set in
//! Mako's Settings are in a file that another program writes: a thread sleeps until its folder
//! changes, and wakes the window when it was that file.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use shell_core::{Appearance, DockConfig};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
use windows::core::HSTRING;

use crate::app_window::AppWakeHandle;

/// Follows the file until it is dropped.
pub(super) struct MakoLook {
    path: PathBuf,
    /// The file is another one than was last read.
    news: Arc<AtomicBool>,
    /// Set as this goes, for the thread to end.
    over: Option<Arc<OwnedHandle>>,
}

impl MakoLook {
    pub(super) fn follow(path: PathBuf, wake: AppWakeHandle) -> Self {
        let news = Arc::new(AtomicBool::new(false));
        // SAFETY: An event of this program's own, closed once neither side has it.
        let over = unsafe { CreateEventW(None, true, false, None) }
            .ok()
            .map(|event| Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) }));
        if let Some(over) = over.clone() {
            let (path, news) = (path.clone(), news.clone());
            // Without it, the look is the one Sonari opened with.
            let _ = std::thread::Builder::new().name("sonari-mako-look".into()).spawn(move || watch(&path, &news, &over, wake));
        }
        Self { path, news, over }
    }

    /// Mako's look, when its file changed since it was last asked about.
    pub(super) fn changed(&self) -> Option<Appearance> {
        self.news.swap(false, Ordering::AcqRel).then(|| read(&self.path)).flatten()
    }
}

impl Drop for MakoLook {
    fn drop(&mut self) {
        if let Some(over) = &self.over {
            // SAFETY: The event is open for as long as this has it.
            let _ = unsafe { SetEvent(HANDLE(over.as_raw_handle())) };
        }
    }
}

/// What the file says, only read: another program's to write. `None` while it is not whole.
fn read(path: &Path) -> Option<Appearance> {
    let text = std::fs::read_to_string(path).ok()?;
    DockConfig::from_json_str(&text).ok().map(|config| config.appearance())
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let about = std::fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len()))
}

fn watch(path: &Path, news: &AtomicBool, over: &OwnedHandle, wake: AppWakeHandle) {
    let Some(folder) = path.parent() else {
        return;
    };
    let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    // SAFETY: The folder is only watched, by this thread alone, which closes what it opened; the
    // event is open for as long as the thread runs.
    unsafe {
        let Ok(change) = FindFirstChangeNotificationW(&HSTRING::from(folder), false, what) else {
            return;
        };
        // It may have changed between the opening of the window and now.
        let mut seen = stamp(path);
        news.store(true, Ordering::Release);
        wake.wake();
        // Sleeps until something is written there, or this is over.
        while WaitForMultipleObjects(&[HANDLE(over.as_raw_handle()), change], false, INFINITE).0 == WAIT_OBJECT_0.0 + 1 {
            let now = stamp(path);
            if now.is_some() && now != seen {
                seen = now;
                news.store(true, Ordering::Release);
                wake.wake();
            }
            if FindNextChangeNotification(change).is_err() {
                break;
            }
        }
        let _ = FindCloseChangeNotification(change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::GlassMode;
    use std::time::{Duration, Instant};

    fn wait_for(look: &MakoLook) -> Option<Appearance> {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Some(found) = look.changed() {
                return Some(found);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn what_mako_writes_arrives_and_what_others_write_there_does_not() {
        let folder = std::env::temp_dir().join(format!("mako-look-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("dock.json");
        let mut config = DockConfig::default_windows_pins();
        config.save(&path).unwrap();
        let look = MakoLook::follow(path.clone(), AppWakeHandle::noop_for_test());
        assert_eq!(wait_for(&look), Some(config.appearance()), "as it is once it is watched");

        let mut glass = config.appearance().glass;
        glass.style = GlassMode::DynamicDark;
        config.liquid_glass = Some(glass);
        config.save(&path).unwrap();
        assert_eq!(wait_for(&look).map(|a| a.glass.style), Some(GlassMode::DynamicDark));

        // Sonari's own files are in the same folder.
        std::fs::write(folder.join("sonari.json"), "{}").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(look.changed(), None);

        // Half a file is no look, and nothing is written in its place.
        std::fs::write(&path, "{ \"liquid_glass\":").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(look.changed(), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ \"liquid_glass\":");

        drop(look);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
