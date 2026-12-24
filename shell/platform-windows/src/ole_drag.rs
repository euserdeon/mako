//! External OLE drag-out (`IDropSource` + `IDataObject` + `SHDoDragDrop`) for Mako Finder.
//!
//! Uses the Windows Shell's own `IShellItemArray::BindToHandler(BHID_DataObject)` so dragged
//! files carry the exact same clipboard formats as Windows Explorer (`CF_HDROP`,
//! `Shell IDList Array`, `FileNameW`, full `SetData` support, and **no** spurious
//! `CF_UNICODETEXT` that confuses Electron/Discord drop zones). Falls back to an in-process
//! `MakoDataObject` (with real `SetData` storage and no `CF_UNICODETEXT`) if the Shell cannot
//! bind a path.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use shell_core::IconBitmap;
use shell_core::sonari::links::{Link, clipboard_html, link_html, shortcut_file, shortcut_name};
use shell_ports::PortError;
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, GlobalFree, HGLOBAL,
    OLE_E_ADVISENOTSUPPORTED, POINT, S_FALSE, S_OK, SIZE,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HBITMAP,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl,
    IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop,
    IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, DROPFILES, FD_FILESIZE, FD_LINKUI, FD_UNICODE,
    FILEDESCRIPTORW, FILEGROUPDESCRIPTORW, IDragSourceHelper, ILFree, SHCreateDataObject, SHDRAGIMAGE, IShellItemArray, SHCreateShellItemArrayFromIDLists,
    SHDoDragDrop, SHParseDisplayName,
};
use windows::core::{BOOL, Error, HRESULT, PCWSTR, Ref, Result as WinResult, implement, w};

const CF_HDROP_ID: u16 = 15;

/// RAII guard initializing OLE STA on the UI thread (required for `DoDragDrop` / `SHDoDragDrop`).
pub struct OleInitGuard {
    active: bool,
}

impl OleInitGuard {
    pub fn init() -> Option<Self> {
        // SAFETY: Initializes OLE on the current STA UI thread; balanced in `Drop`.
        unsafe { OleInitialize(None) }.ok()?;
        Some(Self { active: true })
    }
}

impl Drop for OleInitGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: Balances the successful `OleInitialize` call on this thread.
            unsafe { OleUninitialize() };
        }
    }
}

/// RAII wrapper around a Shell `ITEMIDLIST` allocated by `SHParseDisplayName`.
struct OwnedPidl(*mut ITEMIDLIST);

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Pointer was allocated by `SHParseDisplayName` and is exclusively owned here.
            unsafe { ILFree(Some(self.0)) };
        }
    }
}

/// Strips Win32 verbatim prefixes (`\\?\` / `\\?\UNC\`) so Shell APIs like `SHParseDisplayName`
/// and third-party drop targets receive standard display paths.
fn normalize_shell_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    }
}

/// Builds the Windows Shell's own `IDataObject` for `paths` via `IShellItemArray`, identical to
/// dragging the same files from Windows Explorer.
pub(crate) fn build_shell_data_object(paths: &[PathBuf]) -> WinResult<IDataObject> {
    let mut owned_pidls = Vec::with_capacity(paths.len());
    for path in paths {
        let mut wide: Vec<u16> = normalize_shell_path(path).encode_utf16().collect();
        wide.push(0);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: `wide` is null-terminated UTF-16; `pidl` is wrapped immediately in `OwnedPidl`.
        unsafe {
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)?;
        }
        if pidl.is_null() {
            return Err(Error::from(E_OUTOFMEMORY));
        }
        owned_pidls.push(OwnedPidl(pidl));
    }

    let raw_ptrs: Vec<*const ITEMIDLIST> = owned_pidls
        .iter()
        .map(|p| p.0 as *const ITEMIDLIST)
        .collect();
    // SAFETY: All pointers in `raw_ptrs` remain valid until `owned_pidls` drops at function end.
    let array: IShellItemArray = unsafe { SHCreateShellItemArrayFromIDLists(&raw_ptrs)? };
    // SAFETY: Standard Shell binding to obtain Explorer's native `IDataObject`.
    let data_obj: IDataObject = unsafe { array.BindToHandler(None, &BHID_DataObject)? };
    Ok(data_obj)
}

/// Attaches `Preferred DropEffect` to `data_obj` when the user explicitly requested a copy drag.
fn set_preferred_drop_effect(data_obj: &IDataObject, effect: u32) {
    // SAFETY: Registers or fetches the standard Windows Shell clipboard format ID.
    let cf_preferred = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) } as u16;
    if cf_preferred == 0 {
        return;
    }
    let Ok(hglobal) = build_u32_hglobal(effect) else {
        return;
    };
    let fmt = hglobal_format(cf_preferred);
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
    };
    // SAFETY: Passes ownership (`frelease = true`) of `hglobal` to `data_obj` on success; frees
    // `hglobal` on error so memory is never leaked.
    if unsafe { data_obj.SetData(&fmt, &medium, true) }.is_err() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
    }
}

#[implement(IDropSource)]
struct MakoDropSource;

impl IDropSource_Impl for MakoDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[implement(IEnumFORMATETC)]
struct MakoEnumFormatEtc {
    format_ids: Vec<u16>,
    index: AtomicUsize,
}

impl IEnumFORMATETC_Impl for MakoEnumFormatEtc_Impl {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if rgelt.is_null() {
            return E_POINTER;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let cur = self.index.load(Ordering::Relaxed);
            if cur >= self.format_ids.len() {
                break;
            }
            if self
                .index
                .compare_exchange(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                // SAFETY: `rgelt` has capacity for `celt` `FORMATETC` elements per COM contract.
                unsafe {
                    rgelt
                        .add(fetched as usize)
                        .write(hglobal_format(self.format_ids[cur]));
                }
                fetched += 1;
            }
        }
        if !pceltfetched.is_null() {
            // SAFETY: Caller provided non-null out pointer for fetched count.
            unsafe { *pceltfetched = fetched };
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> WinResult<()> {
        let prev = self.index.fetch_add(celt as usize, Ordering::AcqRel);
        if prev.saturating_add(celt as usize) <= self.format_ids.len() {
            Ok(())
        } else {
            self.index.store(self.format_ids.len(), Ordering::Release);
            Err(Error::from(S_FALSE))
        }
    }

    fn Reset(&self) -> WinResult<()> {
        self.index.store(0, Ordering::Release);
        Ok(())
    }

    fn Clone(&self) -> WinResult<IEnumFORMATETC> {
        let cloned = MakoEnumFormatEtc {
            format_ids: self.format_ids.clone(),
            index: AtomicUsize::new(self.index.load(Ordering::Acquire)),
        };
        Ok(cloned.into())
    }
}

/// Owned entry stored by `IDataObject::SetData` (e.g. `DropDescription`, `DragImageBits`,
/// `Performed DropEffect`, `InShellDragLoop` written by OLE drop targets and `IDropTargetHelper`).
struct StoredFormat {
    cf: u16,
    bytes: Vec<u8>,
}

#[implement(IDataObject)]
struct MakoDataObject {
    paths: Vec<String>,
    copy_mode: bool,
    cf_preferred_drop_effect: u16,
    cf_filename_w: u16,
    extra: Mutex<Vec<StoredFormat>>,
}

impl MakoDataObject {
    fn new(paths: &[PathBuf], copy_mode: bool) -> Self {
        // SAFETY: Registers or fetches standard Windows Shell clipboard format IDs.
        let cf_preferred =
            unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) } as u16;
        let cf_filename_w = unsafe { RegisterClipboardFormatW(w!("FileNameW")) } as u16;

        let normalized: Vec<String> = paths.iter().map(|p| normalize_shell_path(p)).collect();

        Self {
            paths: normalized,
            copy_mode,
            cf_preferred_drop_effect: cf_preferred,
            cf_filename_w,
            extra: Mutex::new(Vec::new()),
        }
    }

    fn all_format_ids(&self) -> Vec<u16> {
        let mut ids = Vec::new();
        if !self.paths.is_empty() {
            ids.push(CF_HDROP_ID);
        }
        if self.copy_mode && self.cf_preferred_drop_effect != 0 {
            ids.push(self.cf_preferred_drop_effect);
        }
        if self.paths.len() == 1 && self.cf_filename_w != 0 {
            ids.push(self.cf_filename_w);
        }
        if let Ok(extra) = self.extra.lock() {
            for item in extra.iter() {
                if !ids.contains(&item.cf) {
                    ids.push(item.cf);
                }
            }
        }
        ids
    }

    fn supports(&self, fmt: &FORMATETC) -> bool {
        if (fmt.tymed & TYMED_HGLOBAL.0 as u32) == 0 {
            return false;
        }
        if fmt.dwAspect != DVASPECT_CONTENT.0 {
            return false;
        }
        if (fmt.cfFormat == CF_HDROP_ID && !self.paths.is_empty())
            || (self.copy_mode
                && self.cf_preferred_drop_effect != 0
                && fmt.cfFormat == self.cf_preferred_drop_effect)
            || (self.paths.len() == 1
                && self.cf_filename_w != 0
                && fmt.cfFormat == self.cf_filename_w)
        {
            return true;
        }
        self.extra
            .lock()
            .ok()
            .is_some_and(|extra| extra.iter().any(|item| item.cf == fmt.cfFormat))
    }

    fn build_hdrop_hglobal(&self) -> WinResult<HGLOBAL> {
        let mut wide_paths: Vec<u16> = Vec::new();
        for p in &self.paths {
            wide_paths.extend(p.encode_utf16());
            wide_paths.push(0);
        }
        wide_paths.push(0);

        let header_size = std::mem::size_of::<DROPFILES>();
        let payload_bytes = wide_paths.len() * std::mem::size_of::<u16>();
        let total = header_size + payload_bytes;

        let hglobal = alloc_hglobal(total)?;
        // SAFETY: Locks newly allocated `GMEM_MOVEABLE` block of `total` bytes.
        let ptr = unsafe { GlobalLock(hglobal) };
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            return Err(Error::from(E_OUTOFMEMORY));
        }
        unsafe {
            let header = ptr.cast::<DROPFILES>();
            header.write(DROPFILES {
                pFiles: header_size as u32,
                pt: POINT { x: 0, y: 0 },
                fNC: BOOL(0),
                fWide: BOOL(1),
            });
            let dst = ptr.cast::<u8>().add(header_size).cast::<u16>();
            std::ptr::copy_nonoverlapping(wide_paths.as_ptr(), dst, wide_paths.len());
            let _ = GlobalUnlock(hglobal);
        }
        Ok(hglobal)
    }

    fn build_filename_w_hglobal(&self) -> WinResult<HGLOBAL> {
        let path = self.paths.first().ok_or_else(|| Error::from(DV_E_FORMATETC))?;
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        let bytes = wide.len() * std::mem::size_of::<u16>();
        let hglobal = alloc_hglobal(bytes)?;
        let ptr = unsafe { GlobalLock(hglobal) };
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            return Err(Error::from(E_OUTOFMEMORY));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(hglobal);
        }
        Ok(hglobal)
    }
}

impl IDataObject_Impl for MakoDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(Error::from(E_POINTER));
        }
        // SAFETY: Caller passes a valid `FORMATETC` pointer per `IDataObject::GetData` contract.
        let fmt = unsafe { &*pformatetcin };
        if !self.supports(fmt) {
            return Err(Error::from(DV_E_FORMATETC));
        }

        // Extra formats stored via `SetData` override defaults when present.
        let stored = self.extra.lock().ok().and_then(|extra| {
            extra
                .iter()
                .find(|item| item.cf == fmt.cfFormat)
                .map(|item| item.bytes.clone())
        });

        let hglobal = if let Some(bytes) = stored {
            build_bytes_hglobal(&bytes)?
        } else if fmt.cfFormat == CF_HDROP_ID {
            self.build_hdrop_hglobal()?
        } else if self.copy_mode
            && self.cf_preferred_drop_effect != 0
            && fmt.cfFormat == self.cf_preferred_drop_effect
        {
            build_u32_hglobal(DROPEFFECT_COPY.0)?
        } else if self.paths.len() == 1
            && self.cf_filename_w != 0
            && fmt.cfFormat == self.cf_filename_w
        {
            self.build_filename_w_hglobal()?
        } else {
            return Err(Error::from(DV_E_FORMATETC));
        };

        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return E_POINTER;
        }
        // SAFETY: Valid `FORMATETC` pointer from COM caller.
        let fmt = unsafe { &*pformatetc };
        if self.supports(fmt) { S_OK } else { DV_E_FORMATETC }
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if !pformatetcout.is_null() {
            // SAFETY: Zeroes `ptd` field per MSDN `GetCanonicalFormatEtc` specification.
            unsafe {
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> WinResult<()> {
        if pformatetc.is_null() || pmedium.is_null() {
            return Err(Error::from(E_POINTER));
        }
        // SAFETY: Caller passes valid COM `FORMATETC` and `STGMEDIUM` pointers.
        let (fmt, medium) = unsafe { (&*pformatetc, &*pmedium) };
        if (fmt.tymed & TYMED_HGLOBAL.0 as u32) == 0 || medium.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(Error::from(DV_E_FORMATETC));
        }
        let hglobal = unsafe { medium.u.hGlobal };
        let size = unsafe { GlobalSize(hglobal) };
        let mut bytes = vec![0u8; size];
        if size > 0 {
            let ptr = unsafe { GlobalLock(hglobal) };
            if ptr.is_null() {
                return Err(Error::from(E_OUTOFMEMORY));
            }
            // SAFETY: `GlobalSize` reported `size` valid bytes locked by `GlobalLock`.
            unsafe {
                std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), bytes.as_mut_ptr(), size);
                let _ = GlobalUnlock(hglobal);
            }
        }
        if frelease.as_bool() {
            // SAFETY: Caller granted ownership of `pmedium` to us when `frelease` is TRUE.
            let mut owned = unsafe { std::ptr::read(pmedium) };
            unsafe { ReleaseStgMedium(&mut owned) };
        }
        if let Ok(mut extra) = self.extra.lock() {
            if let Some(existing) = extra.iter_mut().find(|item| item.cf == fmt.cfFormat) {
                existing.bytes = bytes;
            } else {
                extra.push(StoredFormat {
                    cf: fmt.cfFormat,
                    bytes,
                });
            }
        }
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(Error::from(E_NOTIMPL));
        }
        let enumerator = MakoEnumFormatEtc {
            format_ids: self.all_format_ids(),
            index: AtomicUsize::new(0),
        };
        Ok(enumerator.into())
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<IAdviseSink>,
    ) -> WinResult<u32> {
        Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
        Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(Error::from(OLE_E_ADVISENOTSUPPORTED))
    }
}

fn hglobal_format(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn alloc_hglobal(size: usize) -> WinResult<HGLOBAL> {
    // SAFETY: Allocates moveable global memory handed off to the OLE drop target via `STGMEDIUM`.
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE, size.max(1)) }?;
    if hglobal.0.is_null() {
        return Err(Error::from(E_OUTOFMEMORY));
    }
    Ok(hglobal)
}

fn build_u32_hglobal(value: u32) -> WinResult<HGLOBAL> {
    build_bytes_hglobal(&value.to_ne_bytes())
}

fn build_bytes_hglobal(bytes: &[u8]) -> WinResult<HGLOBAL> {
    let hglobal = alloc_hglobal(bytes.len())?;
    if !bytes.is_empty() {
        let ptr = unsafe { GlobalLock(hglobal) };
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            return Err(Error::from(E_OUTOFMEMORY));
        }
        // SAFETY: `hglobal` was allocated with at least `bytes.len()` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(hglobal);
        }
    }
    Ok(hglobal)
}

/// Runs a blocking Win32 OLE drag-out session for `paths`.
///
/// Prefers the native Windows Shell `IDataObject` + `SHDoDragDrop` (matching Windows Explorer
/// byte-for-byte for Electron/Discord, browsers, editors, and the Mako Dock), falling back to
/// `MakoDataObject` + `DoDragDrop` if Shell binding fails.
///
/// Returns the resulting `DROPEFFECT` bitmask (`0` if canceled).
pub fn start_ole_file_drag(paths: &[PathBuf], copy_mode: bool) -> Result<u32, PortError> {
    if paths.is_empty() {
        return Ok(DROPEFFECT_NONE.0);
    }
    start_ole_drag_dressed(paths, copy_mode, |_| {})
}

/// Puts `bytes` into `data` as `format`.
fn give(data: &IDataObject, format: &FORMATETC, bytes: &[u8]) -> WinResult<()> {
    let hglobal = build_bytes_hglobal(bytes)?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
    };
    // SAFETY: The data keeps what it is given, which is freed here when it does not take it.
    unsafe {
        data.SetData(format, &medium, true).inspect_err(|_| {
            let _ = GlobalFree(Some(hglobal));
        })
    }
}

/// The number Windows has for the format called `name`.
pub(crate) fn format_named(name: PCWSTR) -> u16 {
    // SAFETY: The name is a text of the program's own.
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

/// The wide text `data` holds as `format`, up to its end.
pub(crate) fn text_in(data: &IDataObject, format: u16) -> Option<String> {
    /// Nothing dragged here is worth more.
    const LONGEST: usize = 1 << 20;
    // SAFETY: What is given is read within its size and let go of.
    unsafe {
        let mut medium = data.GetData(&hglobal_format(format)).ok()?;
        let mut text = None;
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let held = medium.u.hGlobal;
            let at = GlobalLock(held).cast::<u16>();
            if !at.is_null() {
                let all = std::slice::from_raw_parts(at, (GlobalSize(held) / 2).min(LONGEST));
                let end = all.iter().position(|unit| *unit == 0).unwrap_or(all.len());
                text = Some(String::from_utf16_lossy(&all[..end]));
            }
            let _ = GlobalUnlock(held);
        }
        ReleaseStgMedium(&mut medium);
        text
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// `text`, as an app gives what is marked in it.
pub(crate) fn text_data(text: &str) -> WinResult<IDataObject> {
    // SAFETY: An empty object of the shell's, on a thread with OLE.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None)? };
    give(&data, &hglobal_format(CF_UNICODETEXT.0), &wide(text))?;
    Ok(data)
}

/// Puts in `data` a file that is on no disk yet: its name and what is in it, as browsers do.
fn give_file(data: &IDataObject, name: &str, content: &[u8]) -> WinResult<()> {
    let mut called = [0u16; 260];
    for (to, unit) in called[..259].iter_mut().zip(name.encode_utf16()) {
        *to = unit;
    }
    let about = FILEDESCRIPTORW {
        dwFlags: (FD_FILESIZE.0 | FD_LINKUI.0 | FD_UNICODE.0) as u32,
        nFileSizeLow: content.len() as u32,
        cFileName: called,
        ..Default::default()
    };
    let files = FILEGROUPDESCRIPTORW { cItems: 1, fgd: [about] };
    // SAFETY: A plain structure of the shell's, read as the bytes it is made of.
    let files = unsafe {
        std::slice::from_raw_parts((&raw const files).cast::<u8>(), size_of::<FILEGROUPDESCRIPTORW>())
    };
    give(data, &hglobal_format(format_named(w!("FileGroupDescriptorW"))), files)?;
    give(data, &FORMATETC { lindex: 0, ..hglobal_format(format_named(w!("FileContents"))) }, content)
}

/// A file that is on no disk yet, alone.
#[cfg(test)]
pub(crate) fn file_data(name: &str, content: &[u8]) -> WinResult<IDataObject> {
    // SAFETY: An empty object of the shell's, on a thread with OLE.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None)? };
    give_file(&data, name, content)?;
    Ok(data)
}

/// `link`, as browsers give one: a shortcut file for a folder, an address for another browser, a
/// link for a text with formats, and its address for everything else.
pub(crate) fn link_data(link: &Link) -> WinResult<IDataObject> {
    let mut narrow = link.url.clone().into_bytes();
    narrow.push(0);
    let mut html = clipboard_html(&link_html(link)).into_bytes();
    html.push(0);
    let data = text_data(&link.url)?;
    give_file(&data, &shortcut_name(link), shortcut_file(&link.url).as_bytes())?;
    let named = |name: PCWSTR, bytes: &[u8]| give(&data, &hglobal_format(format_named(name)), bytes);
    named(w!("text/x-moz-url"), &wide(&format!("{}\n{}", link.url, link.title)))?;
    named(w!("UniformResourceLocatorW"), &wide(&link.url))?;
    named(w!("UniformResourceLocator"), &narrow)?;
    named(w!("HTML Format"), &html)?;
    Ok(data)
}

/// Whether one of the buttons something is dragged with is down.
pub(crate) fn drag_button_is_down() -> bool {
    // SAFETY: Plain read.
    [VK_LBUTTON, VK_RBUTTON].iter().any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
}

/// Drags `data` until it is let go, and says what was done with it. On a thread with OLE.
pub(crate) fn drag_data(data: &IDataObject, allowed: DROPEFFECT) -> WinResult<DROPEFFECT> {
    let source: IDropSource = MakoDropSource.into();
    // SAFETY: Both live until the drag is over, which is when this returns.
    unsafe { SHDoDragDrop(None, data, Some(&source), allowed) }
}

/// Drags `text` out, as an app does with what is marked in it.
pub(crate) fn start_ole_text_drag(text: &str) -> WinResult<()> {
    drag_data(&text_data(text)?, DROPEFFECT_COPY).map(|_| ())
}

/// Puts a picture on a drag, for every window it passes over.
pub(crate) fn dress(data: &IDataObject, picture: &IconBitmap, hot: (i32, i32)) {
    let (width, height) = (picture.width as i32, picture.height as i32);
    let about = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // From the top down.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: The bitmap has as many pixels as the picture, which is checked; the helper takes
    // the bitmap over when it succeeds, and it is freed here when it does not.
    unsafe {
        let Ok(bitmap) = CreateDIBSection(None, &raw const about, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            return;
        };
        if bits.is_null() || !picture.is_valid() {
            free(bitmap);
            return;
        }
        std::ptr::copy_nonoverlapping(
            picture.bgra_premul.as_ptr(),
            bits.cast::<u32>(),
            (width * height) as usize,
        );
        let image = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: width,
                cy: height,
            },
            ptOffset: POINT { x: hot.0, y: hot.1 },
            hbmpDragImage: bitmap,
            ..Default::default()
        };
        let taken = CoCreateInstance::<_, IDragSourceHelper>(
            &CLSID_DragDropHelper,
            None,
            CLSCTX_INPROC_SERVER,
        )
        .and_then(|helper| helper.InitializeFromBitmap(&raw const image, data));
        if taken.is_err() {
            free(bitmap);
        }
    }
}

unsafe fn free(bitmap: HBITMAP) {
    // SAFETY: The caller owns the bitmap and does not use it again.
    let _ = unsafe { DeleteObject(bitmap.into()) };
}

/// `start_ole_file_drag`, with `dress` given the data before the drag starts, to put a picture
/// on it. With no paths, nothing but the window it started from can take it.
pub(crate) fn start_ole_drag_dressed(
    paths: &[PathBuf],
    copy_mode: bool,
    dress: impl FnOnce(&IDataObject),
) -> Result<u32, PortError> {

    let drop_src: IDropSource = MakoDropSource.into();
    let allowed = if copy_mode {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK
    };
    let mut performed = DROPEFFECT_NONE;

    if !paths.is_empty()
        && let Ok(shell_data) = build_shell_data_object(paths)
    {
        dress(&shell_data);
        if copy_mode {
            set_preferred_drop_effect(&shell_data, DROPEFFECT_COPY.0);
        }
        // SAFETY: Valid Shell `IDataObject` and `IDropSource` on an OLE-initialized STA thread.
        let res = unsafe { SHDoDragDrop(None, &shell_data, Some(&drop_src), allowed) };
        return match res {
            Ok(effect) => Ok(effect.0),
            Err(err) if err.code() == DRAGDROP_S_DROP || err.code() == DRAGDROP_S_CANCEL => {
                Ok(DROPEFFECT_NONE.0)
            }
            Err(err) => Err(PortError::OsError {
                op: "SHDoDragDrop",
                message: format!("HRESULT 0x{:08X}", err.code().0 as u32),
            }),
        };
    }

    let data_obj: IDataObject = MakoDataObject::new(paths, copy_mode).into();
    dress(&data_obj);
    // SAFETY: Valid COM `IDataObject` and `IDropSource` instances on an OLE-initialized STA thread.
    let hr = unsafe { DoDragDrop(&data_obj, &drop_src, allowed, &mut performed) };
    if hr == DRAGDROP_S_DROP || hr == DRAGDROP_S_CANCEL || hr == S_OK {
        Ok(performed.0)
    } else {
        Err(PortError::OsError {
            op: "DoDragDrop",
            message: format!("HRESULT 0x{:08X}", hr.0 as u32),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CF_UNICODETEXT_ID: u16 = 13;

    #[test]
    fn a_link_let_go_on_a_folder_is_a_shortcut_there() {
        use windows::Win32::System::Ole::IDropTarget;
        use windows::Win32::UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName};
        let _ole = OleInitGuard::init();
        let folder = std::env::temp_dir().join(format!("mako-link-drop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let link = Link { url: "https://a.com/?b=1".into(), title: "A page".into() };
        let data = link_data(&link).unwrap();
        let name = windows::core::HSTRING::from(folder.as_os_str());
        // SAFETY: The shell's own target of a folder of this test, told of a drag as OLE would.
        let effect = unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&name, None).unwrap();
            let target: IDropTarget = item.BindToHandler(None, &BHID_SFUIObject).unwrap();
            let mut effect = DROPEFFECT_COPY | DROPEFFECT_LINK;
            let at = windows::Win32::Foundation::POINTL::default();
            target.DragEnter(&data, MK_LBUTTON, at, &mut effect).unwrap();
            effect = DROPEFFECT_COPY | DROPEFFECT_LINK;
            target.Drop(&data, MODIFIERKEYS_FLAGS(0), at, &mut effect).unwrap();
            effect
        };
        let made = folder.join("A page.url");
        let content = std::fs::read_to_string(&made);
        let _ = std::fs::remove_dir_all(&folder);
        assert_ne!(effect, DROPEFFECT_NONE);
        assert_eq!(content.unwrap(), shortcut_file(&link.url));
    }

    #[test]
    fn normalize_shell_path_strips_verbatim_prefixes() {
        assert_eq!(
            normalize_shell_path(Path::new(r"\\?\C:\Users\Alex\photo.png")),
            r"C:\Users\Alex\photo.png"
        );
        assert_eq!(
            normalize_shell_path(Path::new(r"\\?\UNC\nas\share\clip.mp4")),
            r"\\nas\share\clip.mp4"
        );
        assert_eq!(
            normalize_shell_path(Path::new(r"D:\Games\save.dat")),
            r"D:\Games\save.dat"
        );
    }

    #[test]
    fn fallback_data_object_omits_unicode_text_and_supports_set_data() {
        let obj: IDataObject =
            MakoDataObject::new(&[PathBuf::from(r"C:\Users\Alex\image.png")], false).into();

        // Must expose CF_HDROP and MUST NOT advertise CF_UNICODETEXT (which breaks Electron/Discord).
        let hdrop_fmt = hglobal_format(CF_HDROP_ID);
        let text_fmt = hglobal_format(CF_UNICODETEXT_ID);
        assert_eq!(unsafe { obj.QueryGetData(&hdrop_fmt) }, S_OK);
        assert_ne!(unsafe { obj.QueryGetData(&text_fmt) }, S_OK);

        // Must accept `SetData` (e.g. `DropDescription` / `Performed DropEffect`) and return it back.
        let custom_cf = unsafe { RegisterClipboardFormatW(w!("Performed DropEffect")) } as u16;
        let custom_fmt = hglobal_format(custom_cf);
        let hglobal = build_u32_hglobal(DROPEFFECT_COPY.0).unwrap();
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        };
        unsafe { obj.SetData(&custom_fmt, &medium, true) }.expect("SetData must succeed");
        assert_eq!(unsafe { obj.QueryGetData(&custom_fmt) }, S_OK);
        let mut got = unsafe { obj.GetData(&custom_fmt) }.expect("GetData returns stored format");
        unsafe {
            let ptr = GlobalLock(got.u.hGlobal);
            assert!(!ptr.is_null());
            assert_eq!(ptr.cast::<u32>().read(), DROPEFFECT_COPY.0);
            let _ = GlobalUnlock(got.u.hGlobal);
            ReleaseStgMedium(&mut got);
        }
    }

    #[test]
    fn shell_data_object_binds_real_file_with_hdrop_and_without_unicode_text() {
        let _ole = OleInitGuard::init();
        let path = std::env::temp_dir().join(format!("mako-ole-drag-{}.txt", std::process::id()));
        std::fs::write(&path, b"mako").expect("create temp test file");

        let data = build_shell_data_object(std::slice::from_ref(&path))
            .expect("Windows Shell must build IDataObject for existing file");
        let hdrop_fmt = hglobal_format(CF_HDROP_ID);
        let text_fmt = hglobal_format(CF_UNICODETEXT_ID);
        assert_eq!(unsafe { data.QueryGetData(&hdrop_fmt) }, S_OK);
        assert_ne!(unsafe { data.QueryGetData(&text_fmt) }, S_OK);

        let _ = std::fs::remove_file(&path);
    }
}
