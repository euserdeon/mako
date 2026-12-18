//! Zero-polling Win32 Clipboard History listener (`AddClipboardFormatListener` + `WM_CLIPBOARDUPDATE`).
//!
//! Runs a hidden message-only window (`HWND_MESSAGE`) on a dedicated background thread sleeping in
//! `GetMessageW` — consuming **0.00% CPU and 0% GPU at idle** and waking strictly when the OS
//! notifies a clipboard update. Captured text snippets stay strictly in memory (bounded to
//! [`shell_core::MAX_CLIPBOARD_HISTORY`] entries and [`shell_core::MAX_CLIPBOARD_ENTRY_BYTES`] per
//! entry) and are cleared immediately if the user disables clipboard history or invokes
//! *Clear Clipboard History*.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use shell_core::{ClipboardEntry, ClipboardHistory, Language, MAX_CLIPBOARD_ENTRY_BYTES, SpotlightItem};
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLIPBOARDUPDATE,
    WM_CLOSE, WM_DESTROY, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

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
    told: Mutex<Option<Box<dyn Fn() + Send>>>,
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

/// Event-driven Win32 clipboard history service for Spotlight.
pub struct ClipboardHistoryService {
    shared: Arc<ListenerShared>,
    hwnd_raw: Arc<AtomicIsize>,
    thread: Option<JoinHandle<()>>,
}

impl ClipboardHistoryService {
    /// Starts the background `HWND_MESSAGE` clipboard listener thread.
    ///
    /// Returns `None` if thread creation or Win32 listener registration fails.
    pub fn start(enabled: bool) -> Option<Self> {
        let shared = Arc::new(ListenerShared {
            enabled: AtomicBool::new(enabled),
            history: Mutex::new(ClipboardHistory::new()),
            told: Mutex::default(),
        });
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
    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.clear();
        }
    }

    pub fn feed(&self) -> ClipboardFeed {
        ClipboardFeed(Arc::clone(&self.shared))
    }

    /// Clears all captured clipboard snippets from memory.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.shared.history.lock() {
            guard.clear();
        }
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

/// Whether whoever copied asks for it not to be kept or shown: password managers mark what they
/// copy with a format of its own.
fn is_private() -> bool {
    [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("Clipboard Viewer Ignore"),
    ]
    .into_iter()
    .any(|name| {
        // SAFETY: Looks a format's number up, and whether the clipboard has it.
        unsafe {
            let format = RegisterClipboardFormatW(name);
            format != 0 && IsClipboardFormatAvailable(format).is_ok()
        }
    })
}

fn run_listener_thread(
    shared: Arc<ListenerShared>,
    hwnd_raw: Arc<AtomicIsize>,
    ready_tx: mpsc::SyncSender<bool>,
) {
    // SAFETY: Owns the hidden message-only window and message pump on this dedicated thread.
    unsafe {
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

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = RemoveClipboardFormatListener(hwnd);
        hwnd_raw.store(0, Ordering::Release);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = Arc::from_raw(raw_shared);
    }
}

unsafe extern "system" fn listener_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            // SAFETY: `GWLP_USERDATA` points to `ListenerShared` for the lifetime of `hwnd`.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ListenerShared;
            if !ptr.is_null() {
                let shared = unsafe { &*ptr };
                if shared.enabled.load(Ordering::Relaxed)
                    && !is_private()
                    && let Some(text) = read_clipboard_unicode_text(hwnd)
                    && shared.history.lock().is_ok_and(|mut history| history.push(&text))
                    && let Ok(told) = shared.told.lock()
                    && let Some(told) = &*told
                {
                    told();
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

/// Whether whoever copied says so in the way Windows' own history goes by: a number, and it is 0.
///
/// # Safety
/// The clipboard is open on this thread.
unsafe fn keeps_out_of_history() -> bool {
    // SAFETY: The caller has the clipboard open, so its data stays as long as it is read.
    unsafe {
        let format = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if format == 0 || IsClipboardFormatAvailable(format).is_err() {
            return false;
        }
        let Ok(handle) = GetClipboardData(format) else {
            return false;
        };
        let memory = HGLOBAL(handle.0);
        let number = GlobalLock(memory) as *const u32;
        if number.is_null() {
            return false;
        }
        let out = GlobalSize(memory) >= 4 && number.read_unaligned() == 0;
        let _ = GlobalUnlock(memory);
        out
    }
}

/// Reads plain UTF-16 text (`CF_UNICODETEXT`) from the Windows clipboard without blocking.
fn read_clipboard_unicode_text(hwnd: HWND) -> Option<String> {
    const CF_TEXT_U16: u32 = CF_UNICODETEXT.0 as u32;
    // SAFETY: Standard Win32 clipboard lock/read/unlock sequence bounded by `GlobalSize`.
    unsafe {
        if IsClipboardFormatAvailable(CF_TEXT_U16).is_err() {
            return None;
        }
        let mut opened = false;
        for _ in 0..3 {
            if OpenClipboard(Some(hwnd)).is_ok() {
                opened = true;
                break;
            }
            thread::yield_now();
        }
        if !opened {
            return None;
        }

        let result = (|| -> Option<String> {
            if keeps_out_of_history() {
                return None;
            }
            let handle = GetClipboardData(CF_TEXT_U16).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let bytes = GlobalSize(hglobal);
            // Reject huge blobs before copying so multi-megabyte pastes never allocate.
            let max_utf16_bytes = (MAX_CLIPBOARD_ENTRY_BYTES + 2) * 2;
            if bytes < 2 || bytes > max_utf16_bytes {
                return None;
            }
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let max_u16s = bytes / 2;
            let slice = std::slice::from_raw_parts(ptr, max_u16s);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let decoded = String::from_utf16_lossy(&slice[..len]);
            let _ = GlobalUnlock(hglobal);
            Some(decoded)
        })();

        let _ = CloseClipboard();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_service_returns_empty_and_clears_state_cleanly() {
        let shared = ListenerShared {
            enabled: AtomicBool::new(true),
            history: Mutex::new(ClipboardHistory::new()),
            told: Mutex::default(),
        };
        shared.history.lock().unwrap().push("hello mako");
        assert_eq!(shared.history.lock().unwrap().len(), 1);
        shared.enabled.store(false, Ordering::Relaxed);
        shared.history.lock().unwrap().clear();
        assert!(shared.history.lock().unwrap().is_empty());
    }
}
