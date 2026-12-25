//! What the emoji picker (`glass_panels/emoji.rs`) and Settings share: the pictures of the emojis,
//! Google's 3D set to download, what the picker remembers, and typing one into an app.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

use crate::tracker::app_to_return_to;

mod album;
mod habits;
pub(crate) mod inline;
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
pub(crate) use pictures::{EmojiPictures, Picture, draw_ahead, group_marks};
pub(crate) use typing::{in_front_again, keys_let_go, paste_into, type_into};

static OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the emojis are on screen.
pub fn emoji_picker_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// A panel is on screen for as long as this lives: the emojis, or the one it is made of.
pub(crate) struct OnScreen(&'static AtomicBool);

impl OnScreen {
    pub(crate) fn now() -> Self {
        Self::of(&OPEN)
    }

    pub(crate) fn of(open: &'static AtomicBool) -> Self {
        open.store(true, Ordering::Release);
        Self(open)
    }
}

impl Drop for OnScreen {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Where an emoji is for, the app in front, and where the picker opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmojiAim {
    app: Option<isize>,
    /// The pointer, on screen.
    pub pointer: Option<(i32, i32)>,
}

impl EmojiAim {
    pub(crate) fn app(self) -> Option<HWND> {
        self.app.map(|app| HWND(app as *mut c_void))
    }
}

/// Reads which app is in front and where the pointer is, now.
pub fn emoji_aim() -> EmojiAim {
    let mut at = POINT::default();
    // SAFETY: Read-only queries, one into a local.
    let (front, known) = unsafe { (GetForegroundWindow(), GetCursorPos(&raw mut at).is_ok()) };
    EmojiAim {
        app: app_to_return_to(front).map(|app| app.0 as isize),
        pointer: known.then_some((at.x, at.y)),
    }
}
