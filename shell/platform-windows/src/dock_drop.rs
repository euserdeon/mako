//! OLE `IDropTarget` implementation for the Mako Dock (`input_hwnd`).
//!
//! Accepts external `CF_HDROP` file drags (from Explorer, Mako Finder, Desktop, etc.) so files
//! can be dragged directly onto Dock targets (Trash in PR 2, Stacks/apps in future PRs).

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{Ref, Result as WinResult, implement};

use crate::ole_drag::OleInitGuard;

const CF_HDROP_ID: u16 = 15;
const MK_CONTROL_MASK: u32 = 0x0008;

#[inline]
fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP_ID,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

pub(crate) fn data_has_files(data: &IDataObject) -> bool {
    let fmt = hdrop_format();
    // SAFETY: `QueryGetData` reads `fmt` synchronously without taking ownership.
    unsafe { data.QueryGetData(&fmt) }.is_ok()
}

pub(crate) fn extract_hdrop_paths(data: &IDataObject) -> Vec<PathBuf> {
    let fmt = hdrop_format();
    // SAFETY: `GetData` returns a `STGMEDIUM` released unconditionally via `ReleaseStgMedium`.
    let Ok(mut medium) = (unsafe { data.GetData(&fmt) }) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: Valid `HGLOBAL` from a `TYMED_HGLOBAL` `CF_HDROP` medium.
        let hglobal = unsafe { medium.u.hGlobal };
        if !hglobal.is_invalid() {
            let hdrop = HDROP(hglobal.0);
            // SAFETY: `0xFFFF_FFFF` queries the number of files in the `HDROP` payload.
            let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
            paths.reserve(count as usize);
            for i in 0..count {
                // SAFETY: Queries required UTF-16 length (excluding NUL) for entry `i`.
                let len = unsafe { DragQueryFileW(hdrop, i, None) };
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len as usize + 1];
                // SAFETY: `buf` has capacity for `len + 1` UTF-16 code units.
                let written = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
                if written > 0 {
                    paths.push(PathBuf::from(String::from_utf16_lossy(
                        &buf[..written as usize],
                    )));
                }
            }
        }
    }
    // SAFETY: Releases the `STGMEDIUM` returned by `IDataObject::GetData`.
    unsafe { ReleaseStgMedium(&mut medium) };
    paths
}

#[inline]
fn resolve_drop_effect(accepts: bool, allowed: DROPEFFECT, copy_preferred: bool) -> DROPEFFECT {
    if !accepts {
        return DROPEFFECT_NONE;
    }
    if copy_preferred && (allowed.0 & DROPEFFECT_COPY.0) != 0 {
        DROPEFFECT_COPY
    } else if (allowed.0 & DROPEFFECT_MOVE.0) != 0 {
        DROPEFFECT_MOVE
    } else if (allowed.0 & DROPEFFECT_COPY.0) != 0 {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_MOVE
    }
}

#[implement(IDropTarget)]
struct DockDropTarget {
    input_hwnd: isize,
    visual_hwnd: isize,
    has_files: AtomicBool,
    has_dirs: AtomicBool,
}

impl DockDropTarget {
    #[inline]
    fn hwnds(&self) -> (HWND, HWND) {
        (
            HWND(self.input_hwnd as *mut c_void),
            HWND(self.visual_hwnd as *mut c_void),
        )
    }
}

impl IDropTarget_Impl for DockDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let has_files = pdataobj.as_ref().is_some_and(data_has_files);
        let has_dirs = if has_files {
            pdataobj
                .as_ref()
                .map(extract_hdrop_paths)
                .is_some_and(|paths| paths.iter().any(|p| p.is_dir()))
        } else {
            false
        };
        self.has_files.store(has_files, Ordering::Release);
        self.has_dirs.store(has_dirs, Ordering::Release);
        let (input_hwnd, visual_hwnd) = self.hwnds();
        let accepts = crate::window::on_ole_drag_over(
            input_hwnd,
            visual_hwnd,
            pt.x,
            pt.y,
            has_files,
            has_dirs,
        );
        let copy_mod = (grfkeystate.0 & MK_CONTROL_MASK) != 0;
        if !pdweffect.is_null() {
            // SAFETY: OLE guarantees `pdweffect` is a valid in/out pointer.
            unsafe {
                *pdweffect = resolve_drop_effect(accepts, *pdweffect, copy_mod);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let (input_hwnd, visual_hwnd) = self.hwnds();
        let accepts = crate::window::on_ole_drag_over(
            input_hwnd,
            visual_hwnd,
            pt.x,
            pt.y,
            self.has_files.load(Ordering::Acquire),
            self.has_dirs.load(Ordering::Acquire),
        );
        let copy_mod = (grfkeystate.0 & MK_CONTROL_MASK) != 0;
        if !pdweffect.is_null() {
            // SAFETY: OLE guarantees `pdweffect` is a valid in/out pointer.
            unsafe {
                *pdweffect = resolve_drop_effect(accepts, *pdweffect, copy_mod);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        self.has_files.store(false, Ordering::Release);
        self.has_dirs.store(false, Ordering::Release);
        let (input_hwnd, _) = self.hwnds();
        crate::window::on_ole_drag_leave(input_hwnd);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        self.has_files.store(false, Ordering::Release);
        self.has_dirs.store(false, Ordering::Release);
        let paths = pdataobj
            .as_ref()
            .map(extract_hdrop_paths)
            .unwrap_or_default();
        let copy_mod = (grfkeystate.0 & MK_CONTROL_MASK) != 0;
        let (input_hwnd, visual_hwnd) = self.hwnds();
        let accepted =
            crate::window::on_ole_drop_files(input_hwnd, visual_hwnd, pt.x, pt.y, paths, copy_mod);
        if !pdweffect.is_null() {
            // SAFETY: OLE guarantees `pdweffect` is a valid in/out pointer.
            unsafe {
                *pdweffect = resolve_drop_effect(accepted, *pdweffect, copy_mod);
            }
        }
        Ok(())
    }
}

/// RAII registration of an OLE `IDropTarget` on the Dock's interactive input window.
///
/// Must be dropped BEFORE `DestroyWindow(input_hwnd)` so `RevokeDragDrop` succeeds cleanly.
pub(crate) struct DockDropTargetGuard {
    input_hwnd: HWND,
    registered: bool,
    // Dropped last so `OleUninitialize` runs after `RevokeDragDrop`.
    _ole: OleInitGuard,
}

impl DockDropTargetGuard {
    pub(crate) fn register(input_hwnd: HWND, visual_hwnd: HWND) -> Option<Self> {
        let ole = OleInitGuard::init()?;
        let target: IDropTarget = DockDropTarget {
            input_hwnd: input_hwnd.0 as isize,
            visual_hwnd: visual_hwnd.0 as isize,
            has_files: AtomicBool::new(false),
            has_dirs: AtomicBool::new(false),
        }
        .into();
        // SAFETY: `input_hwnd` is an owned top-level window on this OLE-initialized STA thread.
        let registered = unsafe { RegisterDragDrop(input_hwnd, &target) }.is_ok();
        Some(Self {
            input_hwnd,
            registered,
            _ole: ole,
        })
    }
}

impl Drop for DockDropTargetGuard {
    fn drop(&mut self) {
        if self.registered && !self.input_hwnd.is_invalid() {
            // SAFETY: Balances `RegisterDragDrop` before `input_hwnd` is destroyed.
            let _ = unsafe { RevokeDragDrop(self.input_hwnd) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_drop_effect_respects_acceptance_and_source_flags() {
        assert_eq!(
            resolve_drop_effect(false, DROPEFFECT_MOVE, false),
            DROPEFFECT_NONE
        );
        assert_eq!(
            resolve_drop_effect(true, DROPEFFECT_MOVE | DROPEFFECT_COPY, false),
            DROPEFFECT_MOVE
        );
        assert_eq!(
            resolve_drop_effect(true, DROPEFFECT_MOVE | DROPEFFECT_COPY, true),
            DROPEFFECT_COPY
        );
        assert_eq!(
            resolve_drop_effect(true, DROPEFFECT_COPY, false),
            DROPEFFECT_COPY
        );
    }

    #[test]
    fn hdrop_format_requests_hglobal_content() {
        let fmt = hdrop_format();
        assert_eq!(fmt.cfFormat, CF_HDROP_ID);
        assert_eq!(fmt.dwAspect, DVASPECT_CONTENT.0);
        assert_eq!(fmt.tymed, TYMED_HGLOBAL.0 as u32);
        assert_eq!(fmt.lindex, -1);
    }
}
