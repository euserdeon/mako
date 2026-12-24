//! What was copied: a hidden window (`HWND_MESSAGE`) on a thread of its own, which sleeps until
//! Windows says there is a new copy (`WM_CLIPBOARDUPDATE`). Nothing runs in between.
//!
//! Two lists come of it, each with its own switch:
//!
//! - the last texts ([`shell_core::ClipboardHistory`]), in memory only, for Spotlight, the
//!   launcher and the island;
//! - [`ClipStore`], the copies of every kind that Win+V shows, encrypted on the disk when they
//!   are to be there after a restart.
//!
//! What whoever copied marks as private goes to neither, and nothing of a copy is ever logged.

mod board;
mod formats;
#[cfg(test)]
mod live;
mod paste;
mod picture;
mod source;
mod store;
mod vault;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use shell_core::{
    Clip, ClipContents, ClipKind, ClipboardEntry, ClipboardHistory, ClipboardPreferences,
    IconBitmap, Language, SpotlightItem,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, HWND_MESSAGE, KillTimer, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SetTimer, SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY, WM_TIMER, WNDCLASSW,
};
use windows::core::PCWSTR;

use board::OpenBoard;
pub use paste::{ClipAim, clip_aim, clipboard_panel_open};
pub(crate) use paste::{panel_on_screen, put_back, reveal};
pub(crate) use store::unix_now;
use store::{ClipStore, Told};
use vault::Vault;

/// The store has files to write or delete.
const WM_APP_SETTLE: u32 = WM_APP + 1;
/// The next copy is past its time.
const TIMER_EXPIRE: usize = 1;

const CLASS_NAME: &[u16] = &[
    b'M' as u16,
    b'a' as u16,
    b'k' as u16,
    b'o' as u16,
    b'C' as u16,
    b'l' as u16,
    b'i' as u16,
    b'p' as u16,
    b'L' as u16,
    b'i' as u16,
    b's' as u16,
    b't' as u16,
    b'e' as u16,
    b'n' as u16,
    b'e' as u16,
    b'r' as u16,
    0,
];

struct ListenerShared {
    enabled: AtomicBool,
    history: Mutex<ClipboardHistory>,
    /// Told of every new text.
    told: Mutex<Option<Told>>,
    /// The copies of Win+V.
    clips: ClipStore,
}

/// What was copied, for a reader on another thread.
#[derive(Clone)]
pub struct ClipboardFeed(Arc<ListenerShared>);

impl ClipboardFeed {
    /// The last `count` texts, one line of each, and each whole.
    pub fn last(&self, count: usize) -> Vec<ClipboardEntry> {
        self.0
            .history
            .lock()
            .map(|history| history.entries().iter().take(count).cloned().collect())
            .unwrap_or_default()
    }

    /// `told` runs on the listener's thread whenever there is a new one, in place of the one
    /// before.
    pub fn on_copy(&self, told: Option<Box<dyn Fn() + Send>>) {
        if let Ok(mut slot) = self.0.told.lock() {
            *slot = told;
        }
    }
}

/// The copies of Win+V, for whoever shows them, from any thread.
#[derive(Clone)]
pub struct Clips(Arc<ListenerShared>);

impl Clips {
    /// Whether Mako keeps them.
    pub fn is_on(&self) -> bool {
        self.0.clips.is_on()
    }

    /// The newest first.
    pub fn list(&self) -> Vec<Clip> {
        self.0.clips.clips()
    }

    /// Another number once the list is another one. Read before the list, never after it.
    pub fn changes(&self) -> u64 {
        self.0.clips.changes()
    }

    /// All of a copy. It may read a file: not for a thread that draws.
    pub fn contents(&self, id: u64) -> Option<ClipContents> {
        self.0.clips.contents(id)
    }

    /// The small picture of a copied image, on a thread with COM. As [`Self::contents`].
    pub fn thumb(&self, id: u64) -> Option<IconBitmap> {
        self.0.clips.thumb(id)
    }

    pub fn can_pin(&self) -> bool {
        self.0.clips.can_pin()
    }

    /// Pins or lets loose, and says whether it did.
    pub fn pin(&self, id: u64, pinned: bool) -> bool {
        self.0.clips.pin(id, pinned)
    }

    /// Deletes a copy, from the texts of Spotlight too.
    pub fn remove(&self, id: u64) {
        let Some(clip) = self.0.clips.remove(id) else {
            return;
        };
        if matches!(clip.kind, ClipKind::Text | ClipKind::Link)
            && let Ok(mut history) = self.0.history.lock()
        {
            history.forget(&clip.text);
        }
    }

    /// Deletes everything that is not pinned, and the texts of Spotlight.
    pub fn clear(&self) {
        self.0.clear();
    }

    /// `told` runs whenever the list changes, on the thread that changed it, until
    /// [`Self::tell_no_more`] is given the number this returns. It must not come back here.
    pub fn on_change(&self, told: Box<dyn Fn() + Send>) -> u64 {
        self.0.clips.on_change(told)
    }

    pub fn tell_no_more(&self, number: u64) {
        self.0.clips.tell_no_more(number);
    }
}

/// Empties what is kept on the disk, but for what is pinned, when no Dock runs to do it.
pub(crate) fn clear_on_disk(rules: ClipboardPreferences) {
    let clips = ClipStore::new(rules, Vault::of_the_user());
    clips.begin();
    clips.clear();
    clips.settle();
}

/// Copies made up for the tests of whoever shows them: no file, and never the real clipboard.
#[cfg(test)]
impl Clips {
    pub(crate) fn made_up() -> Self {
        let keep = shell_core::ClipKeep::Month;
        let rules = ClipboardPreferences { keep, ..ClipboardPreferences::default() };
        let clips = ClipStore::new(rules, None);
        clips.begin();
        Self(Arc::new(ListenerShared::new(false, clips)))
    }

    /// Copies `contents` at `at`, and says which one it is.
    pub(crate) fn copy(
        &self,
        contents: ClipContents,
        app: Option<shell_core::ClipApp>,
        at: i64,
    ) -> u64 {
        let kind = match &contents {
            ClipContents { files, .. } if !files.is_empty() => ClipKind::Files,
            ClipContents { png: Some(_), .. } => ClipKind::Image,
            ClipContents { text, .. } => shell_core::kind_of_text(text.as_deref().unwrap_or_default()),
        };
        let taken = formats::Taken { kind, contents, dib: None };
        assert!(self.0.clips.keep(taken, app, at));
        self.list().iter().max_by_key(|clip| clip.id).expect("it was kept").id
    }
}

impl ListenerShared {
    fn new(enabled: bool, clips: ClipStore) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            history: Mutex::new(ClipboardHistory::new()),
            told: Mutex::default(),
            clips,
        }
    }

    fn forget_texts(&self) {
        if let Ok(mut history) = self.history.lock() {
            history.clear();
        }
    }

    fn clear(&self) {
        self.forget_texts();
        self.clips.clear();
    }

    /// Keeps what is on the clipboard now, where it is to be kept.
    fn hear(&self, window: HWND) {
        let texts = self.enabled.load(Ordering::Relaxed);
        let clips = self.clips.is_on();
        if !texts && !clips {
            return;
        }
        let Some(board) = OpenBoard::open(Some(window)) else {
            return;
        };
        if formats::is_private(&board) {
            return;
        }
        let text = if texts { formats::text_of(&board) } else { None };
        let taken = if clips { formats::take(&board) } else { None };
        let app = if taken.is_some() { source::source() } else { None };
        drop(board);

        if let Some(text) = text
            && self.history.lock().is_ok_and(|mut history| history.push(&text))
            && let Ok(told) = self.told.lock()
            && let Some(told) = &*told
        {
            told();
        }
        if let Some(taken) = taken {
            self.clips.keep(taken, app, unix_now());
        }
    }
}

/// Hears of every copy for as long as Mako runs.
pub struct ClipboardHistoryService {
    shared: Arc<ListenerShared>,
    hwnd_raw: Arc<AtomicIsize>,
    thread: Option<JoinHandle<()>>,
}

impl ClipboardHistoryService {
    /// Starts the background `HWND_MESSAGE` clipboard listener thread.
    ///
    /// Returns `None` if thread creation or Win32 listener registration fails.
    pub fn start(enabled: bool, rules: ClipboardPreferences) -> Option<Self> {
        let clips = ClipStore::new(rules, Vault::of_the_user());
        let shared = Arc::new(ListenerShared::new(enabled, clips));
        let hwnd_raw = Arc::new(AtomicIsize::new(0));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);

        let shared_bg = Arc::clone(&shared);
        let hwnd_bg = Arc::clone(&hwnd_raw);
        let thread = thread::Builder::new()
            .name("mako-clipboard-listener".to_string())
            .spawn(move || run_listener_thread(shared_bg, hwnd_bg, ready_tx))
            .ok()?;

        match ready_rx.recv() {
            Ok(true) => Some(Self {
                shared,
                hwnd_raw,
                thread: Some(thread),
            }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }

    /// Enables or disables capturing new clipboard updates.
    ///
    /// Disabling clears the in-memory history immediately so nothing stays retained while off.
    /// The copies of Win+V have their own switch: [`Self::set_rules`].
    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.shared.forget_texts();
        }
    }

    /// Settings → Default Apps → Clipboard. Turned off, the copies are deleted.
    pub fn set_rules(&self, rules: ClipboardPreferences) {
        self.shared.clips.set_rules(rules);
    }

    pub fn clips(&self) -> Clips {
        Clips(Arc::clone(&self.shared))
    }

    pub fn feed(&self) -> ClipboardFeed {
        ClipboardFeed(Arc::clone(&self.shared))
    }

    /// Deletes every copy that is not pinned.
    pub fn clear(&self) {
        self.shared.clear();
    }

    /// Returns a snapshot of captured clipboard items formatted for Spotlight search.
    pub fn snapshot_spotlight_items(&self, lang: Language) -> Vec<SpotlightItem> {
        if !self.shared.enabled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        self.shared
            .history
            .lock()
            .map(|h| h.build_spotlight_items(lang))
            .unwrap_or_default()
    }
}

impl Drop for ClipboardHistoryService {
    fn drop(&mut self) {
        let raw = self.hwnd_raw.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Posts a clean shutdown message to our own message-only window.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_listener_thread(
    shared: Arc<ListenerShared>,
    hwnd_raw: Arc<AtomicIsize>,
    ready_tx: mpsc::SyncSender<bool>,
) {
    // SAFETY: Owns the hidden message-only window and message pump on this dedicated thread.
    unsafe {
        // For the pictures' codecs.
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(listener_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(CLASS_NAME.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(CLASS_NAME.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) else {
            let _ = ready_tx.send(false);
            return;
        };

        let clips = shared.clips.clone();
        let raw_shared = Arc::into_raw(shared);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_shared as isize);

        if AddClipboardFormatListener(hwnd).is_err() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = Arc::from_raw(raw_shared);
            let _ = DestroyWindow(hwnd);
            let _ = ready_tx.send(false);
            return;
        }

        hwnd_raw.store(hwnd.0 as isize, Ordering::Release);
        let _ = ready_tx.send(true);

        let window = hwnd.0 as isize;
        clips.poke_with(Some(Box::new(move || {
            let window = HWND(window as *mut c_void);
            let _ = PostMessageW(Some(window), WM_APP_SETTLE, WPARAM(0), LPARAM(0));
        })));
        clips.begin();
        settle(hwnd, &clips);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        clips.poke_with(None);
        clips.settle();
        let _ = RemoveClipboardFormatListener(hwnd);
        hwnd_raw.store(0, Ordering::Release);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = Arc::from_raw(raw_shared);
        if com {
            CoUninitialize();
        }
    }
}

/// Makes the files what the list says, and wakes again when the next copy is past its time.
fn settle(window: HWND, clips: &ClipStore) {
    // A copy pasted a month from now is no reason to count so far: Windows' timers end before.
    const LONGEST: i64 = 12 * 60 * 60;
    let next = clips.settle();
    // SAFETY: A timer of this thread's own window.
    unsafe {
        match next {
            Some(seconds) => {
                let wait = seconds.clamp(1, LONGEST) as u32 * 1000;
                SetTimer(Some(window), TIMER_EXPIRE, wait, None);
            }
            None => {
                let _ = KillTimer(Some(window), TIMER_EXPIRE);
            }
        }
    }
}

unsafe extern "system" fn listener_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE | WM_APP_SETTLE | WM_TIMER => {
            // SAFETY: `GWLP_USERDATA` points to `ListenerShared` for the lifetime of `hwnd`.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ListenerShared;
            if !ptr.is_null() {
                let shared = unsafe { &*ptr };
                if msg == WM_CLIPBOARDUPDATE {
                    // What it keeps asks for a `WM_APP_SETTLE`.
                    shared.hear(hwnd);
                } else {
                    settle(hwnd, &shared.clips);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: Destroys our own message-only window; triggers `WM_DESTROY` -> `PostQuitMessage`.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Terminates this background thread's `GetMessageW` loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> ListenerShared {
        ListenerShared::new(true, ClipStore::new(ClipboardPreferences::default(), None))
    }

    #[test]
    fn disabled_service_returns_empty_and_clears_state_cleanly() {
        let shared = shared();
        shared.history.lock().unwrap().push("hello mako");
        assert_eq!(shared.history.lock().unwrap().len(), 1);
        shared.enabled.store(false, Ordering::Relaxed);
        shared.forget_texts();
        assert!(shared.history.lock().unwrap().is_empty());
    }

    #[test]
    fn a_copy_deleted_in_the_list_leaves_spotlight_too() {
        let shared = shared();
        for text in ["one", "two"] {
            shared.history.lock().unwrap().push(text);
            let taken = formats::take(&formats::tests::Fake::text(text)).unwrap();
            shared.clips.keep(taken, None, unix_now());
        }
        let clips = Clips(Arc::new(shared));
        let one = clips.list()[1].id;
        clips.remove(one);
        let texts = || -> Vec<String> {
            let history = clips.0.history.lock().unwrap();
            history.entries().iter().map(|entry| entry.text.clone()).collect()
        };
        assert_eq!(texts(), ["two"]);
        clips.clear();
        assert!(texts().is_empty() && clips.list().is_empty());
    }
}
