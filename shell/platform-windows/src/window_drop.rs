//! Hears of what is dragged over an app's window. Windows asks a drop target at every step what
//! letting go there would do, and only the window knows: each step goes to it as a message of its
//! own, and it answers there and then. The picture that goes with the drag is drawn by the shell.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_APP};
use windows::core::{Ref, Result as WinResult, implement};

use crate::dock_drop::extract_hdrop_paths;
use crate::island::pictures::{has_pictures, saved_pictures};

/// Tells a window to take the step waiting in [`take_step`]. The message itself carries nothing:
/// one sent by another program finds no step.
pub(crate) const DRAGGED_OVER: u32 = WM_APP + 0x5D;

/// What a drag over the window just did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Enter,
    Over,
    Leave,
    Drop,
}

/// What something dragged has to give.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Offer {
    pub files: Vec<PathBuf>,
    /// Pictures that are no files yet, as a browser gives them.
    pub pictures: bool,
}

impl Offer {
    pub(crate) fn of(data: &IDataObject) -> Self {
        let files = extract_hdrop_paths(data);
        Self { pictures: files.is_empty() && has_pictures(data), files }
    }

    pub(crate) fn has_files(&self) -> bool {
        !self.files.is_empty() || self.pictures
    }
}

/// One step of a drag over the window, and its answer.
#[derive(Clone, Debug)]
pub(crate) struct Step {
    pub phase: Phase,
    pub data: Option<IDataObject>,
    pub offer: Rc<Offer>,
    /// Where in the window's client area, in pixels.
    pub at: (i32, i32),
    /// What the source allows; the window leaves here what letting go would do.
    pub effect: DROPEFFECT,
}

impl Step {
    /// A copy, or a link when that is all the source allows.
    pub(crate) fn copies(&self) -> DROPEFFECT {
        if self.effect.contains(DROPEFFECT_COPY) { DROPEFFECT_COPY } else { self.effect & DROPEFFECT_LINK }
    }

    /// The files in it, pictures of a page written to files of their own.
    pub(crate) fn take_files(&self) -> Vec<PathBuf> {
        if self.offer.files.is_empty() { self.data.as_ref().map(saved_pictures).unwrap_or_default() } else { self.offer.files.clone() }
    }
}

#[derive(Clone, Default)]
struct Over {
    data: Option<IDataObject>,
    offer: Rc<Offer>,
    allowed: DROPEFFECT,
}

thread_local! {
    static WAITING: Cell<Option<Step>> = const { Cell::new(None) };
    /// The drag going on over this thread's window.
    static OVER: RefCell<Over> = RefCell::default();
    static PICTURE: RefCell<Option<IDropTargetHelper>> = const { RefCell::new(None) };
}

fn picture() -> Option<IDropTargetHelper> {
    PICTURE.with_borrow(Clone::clone)
}

/// The step the window was just told of.
pub(crate) fn take_step() -> Option<Step> {
    WAITING.take()
}

/// The answer to it.
pub(crate) fn answer_step(step: Step) {
    WAITING.set(Some(step));
}

#[implement(IDropTarget)]
struct Target {
    hwnd: isize,
}

impl Target {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// Has the window take a step, and gives what letting go would do.
    fn ask(&self, phase: Phase, at: POINTL) -> DROPEFFECT {
        let Over { data, offer, allowed } = OVER.with_borrow(Clone::clone);
        let mut client = point(at);
        // SAFETY: Maps a screen point into this thread's own window.
        let _ = unsafe { ScreenToClient(self.hwnd(), &mut client) };
        answer_step(Step { phase, data, offer, at: (client.x, client.y), effect: allowed });
        // SAFETY: This thread's own window; the message has no pointers in it.
        let taken = unsafe { SendMessageW(self.hwnd(), DRAGGED_OVER, Some(WPARAM(0)), Some(LPARAM(0))) };
        // Not taken: the window was in the middle of something else.
        take_step().filter(|_| taken.0 == 1).map_or(DROPEFFECT_NONE, |step| step.effect & allowed)
    }
}

const fn point(at: POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        OVER.set(Over {
            data: data.cloned(),
            offer: Rc::new(data.as_ref().map(Offer::of).unwrap_or_default()),
            // SAFETY: OLE hands a valid in-out pointer.
            allowed: unsafe { *effect },
        });
        let does = self.ask(Phase::Enter, *at);
        // SAFETY: As above; the helper reads the point during the call.
        unsafe {
            *effect = does;
            if let (Some(picture), Some(data)) = (picture(), data.as_ref()) {
                let _ = picture.DragEnter(self.hwnd(), data, &point(*at), does);
            }
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        let does = self.ask(Phase::Over, *at);
        // SAFETY: OLE hands a valid in-out pointer.
        unsafe {
            *effect = does;
            if let Some(picture) = picture() {
                let _ = picture.DragOver(&point(*at), does);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        self.ask(Phase::Leave, POINTL::default());
        OVER.set(Over::default());
        if let Some(picture) = picture() {
            // SAFETY: Balances the helper's `DragEnter`.
            let _ = unsafe { picture.DragLeave() };
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        if let (Some(picture), Some(data)) = (picture(), data.as_ref()) {
            // The picture goes before what was let go is taken in, which may take a while.
            // SAFETY: Ends the helper's picture where the drag was let go; the effect is OLE's.
            let _ = unsafe { picture.Drop(data, &point(*at), *effect) };
        }
        OVER.with_borrow_mut(|over| over.data = data.cloned());
        let does = self.ask(Phase::Drop, *at);
        OVER.set(Over::default());
        // SAFETY: OLE hands a valid in-out pointer.
        unsafe { *effect = does };
        Ok(())
    }
}

/// Has a window hear of drags for as long as it lives. To be let go before the window is.
pub(crate) struct DropTarget {
    hwnd: HWND,
}

impl DropTarget {
    /// The thread has OLE (`OleInitGuard`, which every app window holds) already.
    pub(crate) fn register(hwnd: HWND) -> Option<Self> {
        if picture().is_none() {
            // SAFETY: The shell's own helper, on this thread; without it a drag has no picture.
            PICTURE.set(unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() });
        }
        let target: IDropTarget = Target { hwnd: hwnd.0 as isize }.into();
        // SAFETY: A window of this thread, which has OLE.
        unsafe { RegisterDragDrop(hwnd, &target) }.ok()?;
        Some(Self { hwnd })
    }
}

impl Drop for DropTarget {
    fn drop(&mut self) {
        // SAFETY: Balances `RegisterDragDrop` while the window is still there.
        let _ = unsafe { RevokeDragDrop(self.hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ole_drag::{OleInitGuard, build_shell_data_object, text_data};

    #[test]
    fn files_are_offered_and_words_are_not() {
        let _ole = OleInitGuard::init();
        let folder = std::env::temp_dir().join(format!("mako-window-drop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let files = [folder.join("one.txt"), folder.join("two.txt")];
        for file in &files {
            std::fs::write(file, "x").unwrap();
        }
        let offer = Offer::of(&build_shell_data_object(&files).unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(offer.has_files());
        assert_eq!((offer.files.len(), offer.pictures), (2, false));
        assert_eq!(Offer::of(&text_data("two words").unwrap()), Offer::default());
    }
}
