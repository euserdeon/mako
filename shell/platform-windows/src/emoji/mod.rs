//! What the emoji picker (`glass_panels/emoji.rs`) and Settings share: the pictures of the emojis,
//! Google's 3D set to download, what the picker remembers, and typing one into an app.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

use crate::tracker::app_to_return_to;

mod caret;
mod habits;
mod marks;
mod names;
pub(crate) mod pack;
mod pen;
mod pictures;
mod typing;

pub(crate) use habits::{load_habits, save_habits};
pub(crate) use marks::chevron;
pub(crate) use names::official_name;
pub(crate) use pack::PackState;
pub use pack::finish_emoji_download;
pub(crate) use pen::Face;
pub(crate) use pictures::{EmojiPictures, Picture, group_marks};
pub(crate) use typing::{keys_let_go, type_into};

static OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the emojis are on screen.
pub fn emoji_picker_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// The emojis are on screen for as long as this lives.
pub(crate) struct OnScreen;

impl OnScreen {
    pub(crate) fn now() -> Self {
        OPEN.store(true, Ordering::Release);
        Self
    }
}

impl Drop for OnScreen {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::Release);
    }
}

/// Where an emoji is for: the app in front and, in it, the text cursor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmojiAim {
    app: Option<isize>,
    /// On screen.
    pub caret: Option<ScreenRect>,
    /// The middle of the app's window.
    middle: Option<(i32, i32)>,
}

impl EmojiAim {
    pub(crate) fn app(self) -> Option<HWND> {
        self.app.map(|app| HWND(app as *mut c_void))
    }

    /// A point on the display where one is typing.
    pub fn point(self) -> Option<(i32, i32)> {
        self.caret
            .map(|caret| (caret.x, caret.y + caret.height / 2))
            .or(self.middle)
    }
}

/// Reads where one is typing now. An app that does not answer costs less than a tenth of a second.
pub fn emoji_aim() -> EmojiAim {
    // SAFETY: Read-only query.
    let Some(app) = app_to_return_to(unsafe { GetForegroundWindow() }) else {
        return EmojiAim::default();
    };
    let mut rect = RECT::default();
    // SAFETY: Read-only query into a local; a window already gone just fails.
    let known = unsafe { GetWindowRect(app, &raw mut rect) }.is_ok();
    EmojiAim {
        app: Some(app.0 as isize),
        caret: caret::caret_of(app),
        middle: known.then_some(((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)),
    }
}
