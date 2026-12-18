//! Something dragged from any app, known of from its start: until it is dropped nobody tells the
//! windows of an administrator that there is something over them.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_CAPTUREEND, EVENT_SYSTEM_CAPTURESTART, GetClassNameW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

use super::{Heard, hear};

/// The window OLE has the pointer with for as long as it drags. Moving a window or marking text
/// takes the pointer too, with a window of the app's own.
const DRAGS_WITH: &str = "CLIPBRDWNDCLASS";

/// Tells this thread of each drag that begins and ends. Sleeps until there is one.
pub(super) struct DragWatch(HWINEVENTHOOK);

impl DragWatch {
    pub fn start() -> Option<Self> {
        // Not this process's own: what is taken out of the tray is not brought to it.
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let (from, to) = (EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_CAPTUREEND);
        // SAFETY: An out-of-context hook, called on this thread's message loop.
        let hook = unsafe { SetWinEventHook(from, to, None, Some(heard), 0, 0, flags) };
        (!hook.is_invalid()).then_some(Self(hook))
    }
}

impl Drop for DragWatch {
    fn drop(&mut self) {
        // SAFETY: Set by `start` on this thread.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

unsafe extern "system" fn heard(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let mut name = [0u16; 32];
    // SAFETY: Plain read into a buffer of its own; of a window that is gone there is none.
    let length = unsafe { GetClassNameW(hwnd, &mut name) }.max(0) as usize;
    if String::from_utf16_lossy(&name[..length]) == DRAGS_WITH {
        hear(Heard::Drags(event == EVENT_SYSTEM_CAPTURESTART));
    }
}
