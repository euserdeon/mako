//! Files dragged over the desktop. Where they would go is the desktop's own answer; taking them
//! in is left to Windows: the folder under the pointer (or the program) has a drop target of its
//! own, the one Explorer uses, which knows every kind of data, every disk and every key.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use desktop_ui::DropPlan;
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IBindCtx, IDataObject,
};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::{MK_CONTROL, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CLSID_DragDropHelper, IDropTargetHelper, IShellItem,
    SHCreateItemFromParsingName,
};
use windows::core::{HSTRING, Ref, Result as WinResult, implement};

use super::app;
use crate::dock_drop::extract_hdrop_paths;

thread_local! {
    /// Whether the drag over this thread's windows started from them.
    static OWN_DRAG: Cell<bool> = const { Cell::new(false) };
    /// The drag that is going on. There is one at a time, and OLE tells of it on this thread.
    static OVER: RefCell<Over> = RefCell::default();
    /// Draws the picture of the drag over this thread's windows.
    static PICTURE: RefCell<Option<IDropTargetHelper>> = const { RefCell::new(None) };
}

fn picture() -> Option<IDropTargetHelper> {
    PICTURE.with_borrow(Clone::clone)
}

/// Runs a drag that starts from the desktop, and tells its windows so meanwhile.
pub(super) fn as_own_drag<T>(drag: impl FnOnce() -> T) -> T {
    OWN_DRAG.set(true);
    let done = drag();
    OWN_DRAG.set(false);
    done
}

/// The drop target Windows has for a folder or a program.
fn target_of(path: &Path) -> Option<IDropTarget> {
    let name = HSTRING::from(path.as_os_str());
    // SAFETY: Plain shell calls on this OLE thread, with a string that outlives them.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&name, None::<&IBindCtx>).ok()?;
        item.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject).ok()
    }
}

/// The target a drag is over now, and the keys it was last told of.
#[derive(Default)]
struct Over {
    data: Option<IDataObject>,
    /// What the drag may do, as its source said.
    allowed: DROPEFFECT,
    onto: Option<(PathBuf, IDropTarget)>,
}

#[implement(IDropTarget)]
struct DesktopDrop {
    hwnd: isize,
    /// The user's Desktop folder.
    folder: PathBuf,
}

impl DesktopDrop {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// A copy made from the desktop onto itself is the shell's to do, and a move is ours.
    fn is_own(keys: MODIFIERKEYS_FLAGS) -> bool {
        OWN_DRAG.get() && keys.0 & MK_CONTROL.0 == 0
    }

    /// The path that takes the files under this plan.
    fn taker(&self, plan: &DropPlan) -> Option<PathBuf> {
        match plan {
            DropPlan::Refuse | DropPlan::Placed => None,
            DropPlan::Desktop => Some(self.folder.clone()),
            DropPlan::Onto(path) => Some(path.clone()),
        }
    }

    fn leave_taker(&self) {
        let onto = OVER.with_borrow_mut(|over| over.onto.take());
        if let Some((_, target)) = onto {
            // SAFETY: A target that was entered is left once.
            let _ = unsafe { target.DragLeave() };
        }
    }

    /// Follows the drag to `at`, entering and leaving the targets it passes over. Returns what
    /// a drop would do.
    /// With `ends`, the drag is let go here: a target it is over already is told by its `Drop`,
    /// and not once more of a move. No button is down any more, and by that the shell would
    /// take a drag with the right button, which asks what to do, for one with the left.
    fn follow(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        at: POINTL,
        ends: bool,
    ) -> (DropPlan, DROPEFFECT) {
        let plan = app::drag_over(self.hwnd(), (at.x, at.y), DesktopDrop::is_own(keys));
        let (allowed, data) = OVER.with_borrow(|over| (over.allowed, over.data.clone()));
        let Some(data) = data else {
            return (DropPlan::Refuse, DROPEFFECT_NONE);
        };
        let Some(path) = self.taker(&plan) else {
            self.leave_taker();
            let effect = if plan != DropPlan::Placed {
                DROPEFFECT_NONE
            } else if allowed.0 & DROPEFFECT_MOVE.0 != 0 {
                DROPEFFECT_MOVE
            } else {
                DROPEFFECT(allowed.0 & DROPEFFECT_COPY.0)
            };
            return (plan, effect);
        };
        let same = OVER.with_borrow(|over| {
            let (onto, target) = over.onto.as_ref()?;
            (*onto == path).then(|| target.clone())
        });
        let mut effect = allowed;
        // SAFETY: The target is entered before it is told of anything else, with the data and
        // the effects of the drag that is going on.
        unsafe {
            if let Some(target) = same {
                if !ends && target.DragOver(keys, at, &raw mut effect).is_err() {
                    effect = DROPEFFECT_NONE;
                }
            } else {
                self.leave_taker();
                let entered = target_of(&path)
                    .filter(|target| target.DragEnter(&data, keys, at, &raw mut effect).is_ok());
                match entered {
                    Some(target) => {
                        OVER.with_borrow_mut(|over| over.onto = Some((path, target)));
                    }
                    None => effect = DROPEFFECT_NONE,
                }
            }
        }
        (plan, effect)
    }
}

const fn point(at: POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

impl IDropTarget_Impl for DesktopDrop_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        // SAFETY: OLE hands a valid in-out pointer.
        let allowed = unsafe { *effect };
        OVER.set(Over {
            data: data.cloned(),
            allowed,
            onto: None,
        });
        let (_, does) = self.follow(keys, *at, false);
        // SAFETY: As above; the helper reads the point during the call.
        unsafe {
            *effect = does;
            if let (Some(picture), Some(data)) = (&picture(), data.as_ref()) {
                let _ = picture.DragEnter(self.hwnd(), data, &point(*at), does);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let (_, does) = self.follow(keys, *at, false);
        // SAFETY: OLE hands a valid in-out pointer.
        unsafe {
            *effect = does;
            if let Some(picture) = &picture() {
                let _ = picture.DragOver(&point(*at), does);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        self.leave_taker();
        OVER.set(Over::default());
        app::drag_left(self.hwnd());
        if let Some(picture) = &picture() {
            // SAFETY: Balances the helper's `DragEnter`.
            let _ = unsafe { picture.DragLeave() };
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let (plan, mut does) = self.follow(keys, *at, true);
        if let (Some(picture), Some(data)) = (&picture(), data.as_ref()) {
            // SAFETY: Ends the helper's picture where the drag was let go.
            let _ = unsafe { picture.Drop(data, &point(*at), does) };
        }
        let onto = OVER.with_borrow_mut(|over| over.onto.take());
        let names = if plan == DropPlan::Desktop {
            data.as_ref()
                .map(extract_hdrop_paths)
                .unwrap_or_default()
                .iter()
                .filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
                .collect()
        } else {
            Vec::new()
        };
        app::dropped(self.hwnd(), (at.x, at.y), DesktopDrop::is_own(keys), &names);
        if let (Some((_, target)), Some(data)) = (onto, data.as_ref()) {
            // SAFETY: The target was entered, and gets the drop instead of a leave.
            unsafe {
                does = OVER.with_borrow(|over| over.allowed);
                if target.Drop(data, keys, *at, &raw mut does).is_err() {
                    does = DROPEFFECT_NONE;
                }
            }
        }
        OVER.set(Over::default());
        // SAFETY: OLE hands a valid in-out pointer.
        unsafe { *effect = does };
        Ok(())
    }
}

/// Takes drops on a window for as long as it lives. To be dropped before the window is.
pub(super) struct DropTarget {
    hwnd: HWND,
}

impl DropTarget {
    /// The thread has OLE (`OleInitGuard`) already.
    pub(super) fn register(hwnd: HWND, folder: PathBuf) -> Option<Self> {
        if picture().is_none() {
            // SAFETY: The shell's own helper, on this thread; a drag has no picture without it.
            PICTURE.set(unsafe {
                CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok()
            });
        }
        let target: IDropTarget = DesktopDrop {
            hwnd: hwnd.0 as isize,
            folder,
        }
        .into();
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
