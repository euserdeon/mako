//! Explorer's own desktop icons, hidden while Mako draws the desktop.
//!
//! Only the list that shows them (`SysListView32`) is hidden, with `ShowWindow`, as Mako already
//! does with the taskbar: nothing is written in the registry, no icon is moved and nothing of
//! Mako runs inside Explorer. An Explorer that starts again shows its icons by itself, and so
//! does `shell-recovery.exe` when Mako dies.
//!
//! A user who had the icons hidden already (`HideIcons`, the desktop menu's "Show desktop icons")
//! keeps them hidden: they are only shown again when Explorer itself would.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_SHOW, FindWindowExW, FindWindowW, GetWindowThreadProcessId,
    SW_HIDE, SW_SHOWNA, ShowWindowAsync, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};
use windows::core::{PCWSTR, w};

use crate::window_query::class_name;

const LIST_CLASS: &str = "SysListView32";

/// Explorer's desktop window.
pub(super) fn progman() -> Option<HWND> {
    // SAFETY: Read-only lookup.
    unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }
        .ok()
        .filter(|hwnd| !hwnd.is_invalid())
}

fn child(parent: Option<HWND>, after: Option<HWND>, class: PCWSTR) -> Option<HWND> {
    // SAFETY: Read-only lookup among a window's children (or the top-level windows).
    unsafe { FindWindowExW(parent, after, class, PCWSTR::null()) }
        .ok()
        .filter(|hwnd| !hwnd.is_invalid())
}

/// The list of Explorer's desktop icons. Its parent sits in `Progman`, or in one of the
/// `WorkerW` windows once something asked Explorer to split the wallpaper from the icons.
fn icon_list() -> Option<HWND> {
    let view_of = |parent| child(Some(parent), None, w!("SHELLDLL_DefView"));
    let view = progman().and_then(view_of).or_else(|| {
        let mut worker = None;
        // Far more than Explorer makes.
        for _ in 0..64 {
            worker = child(None, worker, w!("WorkerW"));
            if let Some(view) = view_of(worker?) {
                return Some(view);
            }
        }
        None
    })?;
    child(Some(view), None, w!("SysListView32"))
}

/// Whether the user told Explorer itself not to show desktop icons.
fn hidden_by_the_user() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `value` and `size` are locals of the size a DWORD needs.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("HideIcons"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    read.is_ok() && value != 0
}

/// Shows Explorer's icons again, as they were. Harmless when they were never hidden.
pub fn restore_explorer_icons() {
    if hidden_by_the_user() {
        return;
    }
    if let Some(list) = icon_list() {
        // SAFETY: Shows a window of Explorer's, which answers in its own time: an Explorer that
        // hangs does not hold Mako.
        let _ = unsafe { ShowWindowAsync(list, SW_SHOWNA) };
    }
}

thread_local! {
    /// The list kept hidden, for the hook.
    static KEPT_HIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// Explorer makes the list again, or shows it, when its view is refreshed.
unsafe extern "system" fn on_show(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if child != 0 || !KEPT_HIDDEN.get() || class_name(hwnd) != LIST_CLASS {
        return;
    }
    if icon_list() == Some(hwnd) {
        // SAFETY: As in `hide_now`.
        let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
    }
}

/// Keeps Explorer's icons hidden for as long as it lives.
pub(super) struct ExplorerIconsHidden {
    hook: HWINEVENTHOOK,
}

impl ExplorerIconsHidden {
    pub(super) fn new() -> Self {
        KEPT_HIDDEN.set(true);
        let mut this = Self {
            hook: HWINEVENTHOOK::default(),
        };
        this.hide_now();
        this
    }

    /// Hides them, and follows the Explorer that has them now. Returns whether there was one:
    /// after it starts again, it takes a moment.
    pub(super) fn hide_now(&mut self) -> bool {
        let Some(list) = icon_list() else {
            return false;
        };
        let mut pid = 0;
        // SAFETY: Read-only query.
        let thread = unsafe { GetWindowThreadProcessId(list, Some(&raw mut pid)) };
        self.unhook();
        // SAFETY: Out of context: the events come to this thread's message queue, and nothing is
        // loaded into Explorer. Only the desktop's own thread is followed.
        self.hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(on_show),
                pid,
                thread,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        // Also when it does not show: a window around it may be about to.
        // SAFETY: Hides a window of Explorer's without waiting for it.
        let _ = unsafe { ShowWindowAsync(list, SW_HIDE) };
        true
    }

    fn unhook(&mut self) {
        if !self.hook.is_invalid() {
            // SAFETY: Removes the hook this thread set.
            let _ = unsafe { UnhookWinEvent(self.hook) };
            self.hook = HWINEVENTHOOK::default();
        }
    }
}

impl Drop for ExplorerIconsHidden {
    fn drop(&mut self) {
        KEPT_HIDDEN.set(false);
        self.unhook();
        restore_explorer_icons();
    }
}
