//! External OLE drag-out (`IDropSource` + `IDataObject` + `DoDragDrop`) for Mako Finder.
//!
//! Exposes selected paths as `CF_HDROP`, `Preferred DropEffect`, and (for a single file)
//! `CF_UNICODETEXT` so files can be dragged into Windows Explorer, browsers, and editors.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use shell_ports::PortError;
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, GlobalFree, HGLOBAL,
    OLE_E_ADVISENOTSUPPORTED, POINT, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl,
    IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop,
    IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::{BOOL, Error, HRESULT, Ref, Result as WinResult, implement, w};

const CF_UNICODETEXT_ID: u16 = 13;
const CF_HDROP_ID: u16 = 15;

/// RAII guard initializing OLE STA on the UI thread (required for `DoDragDrop`).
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

#[implement(IDataObject)]
struct MakoDataObject {
    paths: Vec<PathBuf>,
    preferred_drop_effect: u32,
    cf_preferred_drop_effect: u16,
    format_ids: Vec<u16>,
}

impl MakoDataObject {
    fn new(paths: Vec<PathBuf>, copy_mode: bool) -> Self {
        // SAFETY: Registers or fetches the well-known Windows Shell clipboard format ID.
        let cf_preferred =
            unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) } as u16;
        let preferred_drop_effect = if copy_mode {
            DROPEFFECT_COPY.0
        } else {
            DROPEFFECT_MOVE.0
        };

        let mut format_ids = vec![CF_HDROP_ID, cf_preferred];
        if paths.len() == 1 {
            format_ids.push(CF_UNICODETEXT_ID);
        }

        Self {
            paths,
            preferred_drop_effect,
            cf_preferred_drop_effect: cf_preferred,
            format_ids,
        }
    }

    fn supports(&self, fmt: &FORMATETC) -> bool {
        if (fmt.tymed & TYMED_HGLOBAL.0 as u32) == 0 {
            return false;
        }
        if fmt.dwAspect != DVASPECT_CONTENT.0 {
            return false;
        }
        fmt.cfFormat == CF_HDROP_ID
            || fmt.cfFormat == self.cf_preferred_drop_effect
            || (self.paths.len() == 1 && fmt.cfFormat == CF_UNICODETEXT_ID)
    }

    fn build_hdrop_hglobal(&self) -> WinResult<HGLOBAL> {
        let mut wide_paths: Vec<u16> = Vec::new();
        for p in &self.paths {
            wide_paths.extend(p.to_string_lossy().encode_utf16());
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

    fn build_drop_effect_hglobal(&self) -> WinResult<HGLOBAL> {
        let hglobal = alloc_hglobal(std::mem::size_of::<u32>())?;
        let ptr = unsafe { GlobalLock(hglobal) };
        if ptr.is_null() {
            let _ = unsafe { GlobalFree(Some(hglobal)) };
            return Err(Error::from(E_OUTOFMEMORY));
        }
        unsafe {
            ptr.cast::<u32>().write(self.preferred_drop_effect);
            let _ = GlobalUnlock(hglobal);
        }
        Ok(hglobal)
    }

    fn build_unicode_text_hglobal(&self) -> WinResult<HGLOBAL> {
        let path = self.paths.first().ok_or_else(|| Error::from(DV_E_FORMATETC))?;
        let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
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

        let hglobal = if fmt.cfFormat == CF_HDROP_ID {
            self.build_hdrop_hglobal()?
        } else if fmt.cfFormat == self.cf_preferred_drop_effect {
            self.build_drop_effect_hglobal()?
        } else if self.paths.len() == 1 && fmt.cfFormat == CF_UNICODETEXT_ID {
            self.build_unicode_text_hglobal()?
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
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: BOOL,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(Error::from(E_NOTIMPL));
        }
        let enumerator = MakoEnumFormatEtc {
            format_ids: self.format_ids.clone(),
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
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE, size) }?;
    if hglobal.0.is_null() {
        return Err(Error::from(E_OUTOFMEMORY));
    }
    Ok(hglobal)
}

/// Runs a blocking Win32 OLE `DoDragDrop` session for `paths`.
///
/// Returns the resulting `DROPEFFECT` bitmask (`0` if canceled).
pub fn start_ole_file_drag(paths: &[PathBuf], copy_mode: bool) -> Result<u32, PortError> {
    if paths.is_empty() {
        return Ok(DROPEFFECT_NONE.0);
    }

    let data_obj: IDataObject = MakoDataObject::new(paths.to_vec(), copy_mode).into();
    let drop_src: IDropSource = MakoDropSource.into();
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    let mut performed = DROPEFFECT_NONE;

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
