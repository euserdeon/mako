//! Windows `IShellWindows` registration for Mako Finder (`mako-finder.exe`).
//!
//! Why this exists:
//! When Mako Finder is registered as the per-user folder handler
//! (`HKCU\Software\Classes\Folder\shell\open\command`), external apps (Chrome, Edge, VS Code,
//! Discord, etc.) still call Win32 `SHOpenFolderAndSelectItems(pidlFolder, cidl, apidl, flags)`
//! for "Show in folder" / "Abrir na pasta".
//!
//! Internally, `SHOpenFolderAndSelectItems` looks up an `SWC_BROWSER` window in `IShellWindows`
//! navigated to `pidlFolder`, queries `IWebBrowserApp` -> `Document` -> `IServiceProvider` ->
//! `IShellView` / `IFolderView`, and invokes `SelectItem` with `apidl`. Without `IShellWindows`
//! registration, `SHOpenFolderAndSelectItems`:
//! 1. Launches `mako-finder.exe "<folder>"` (dropping the target file name), and
//! 2. Blocks its caller thread for 15-30 seconds waiting for an `IShellWindows` window to appear,
//!    causing subsequent "Show in folder" clicks to stall behind the blocked shell worker thread.
//!
//! Registering Mako Finder's window with `IShellWindows::Register` + `OnNavigate` (pure in-process
//! COM on Finder's STA UI thread, zero DLL injection) resolves both issues at once:
//! - `SHOpenFolderAndSelectItems` finds Mako Finder immediately (<10 ms) with zero hang, and
//! - Windows delivers the exact target file PIDL via `IShellView::SelectItem` /
//!   `IFolderView::SelectAndPositionItems`, which Finder turns into `DockMessage::RevealPath`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use shell_ipc::DockMessage;
use windows::Win32::Foundation::{
    E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, LPARAM, LRESULT, POINT, RECT, SHANDLE_PTR,
    VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO,
    IDispatch, IDispatch_Impl, IServiceProvider, IServiceProvider_Impl, IStream, ITypeInfo,
};
use windows::Win32::System::Ole::{
    IOleWindow_Impl, OLEMENUGROUPWIDTHS, SafeArrayAccessData, SafeArrayCreateVector,
    SafeArrayDestroy, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_ARRAY, VT_UI1};
use windows::Win32::UI::Controls::{LPFNSVADDPROPSHEETPAGE, TBBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERSETTINGS, IFolderView, IFolderView_Impl, ILCombine, ILCreateFromPathW, ILFree, ILGetSize,
    IShellBrowser, IShellBrowser_Impl, IShellView, IShellView_Impl, IShellWindows, IWebBrowser,
    IWebBrowser_Impl, IWebBrowserApp, IWebBrowserApp_Impl, SHGetNameFromIDList,
    SHGetPathFromIDListW, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SWC_BROWSER, ShellWindows,
    _SVGIO,
};
use windows::Win32::UI::WindowsAndMessaging::{HMENU, MSG};
use windows::core::{
    BOOL, BSTR, Error, GUID, HRESULT, Interface, PCWSTR, Ref, Result as WinResult, implement,
};

use crate::finder_window::FinderWakeHandle;
use crate::tracker::to_wide_null;

/// `SVSI_SELECT`: flag bit indicating an item should be selected in `SelectItem`.
const SVSI_SELECT: u32 = 0x0001;

struct OwnedPidl(*mut ITEMIDLIST);

// SAFETY: An owned Win32 PIDL buffer is a plain CoTaskMem allocation with no thread affinity.
unsafe impl Send for OwnedPidl {}

impl OwnedPidl {
    fn from_path(path: &Path) -> Option<Self> {
        let wide = to_wide_null(&path.to_string_lossy());
        // SAFETY: `wide` is NUL-terminated UTF-16; returned PIDL is freed in `Drop`.
        let raw = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
        if raw.is_null() { None } else { Some(Self(raw)) }
    }

    fn as_const(&self) -> *const ITEMIDLIST {
        self.0.cast_const()
    }
}

impl Drop for OwnedPidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: PIDL allocated by `ILCreateFromPathW` / `ILCombine` and owned here.
            unsafe { ILFree(Some(self.0.cast_const())) };
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Packs a raw PIDL into a `VT_ARRAY | VT_UI1` `VARIANT` matching `InitVariantFromBuffer`, which
/// is the format `IShellWindows::OnNavigate` and `IShellWindows::FindWindowSW` expect.
fn pidl_to_variant(pidl: *const ITEMIDLIST) -> Option<VARIANT> {
    if pidl.is_null() {
        return None;
    }
    // SAFETY: `pidl` is a valid non-null `ITEMIDLIST`.
    let size = unsafe { ILGetSize(Some(pidl)) };
    if size == 0 {
        return None;
    }
    // SAFETY: Allocates a 1-D byte `SAFEARRAY` of length `size`.
    let psa = unsafe { SafeArrayCreateVector(VT_UI1, 0, size) };
    if psa.is_null() {
        return None;
    }
    let mut data: *mut c_void = std::ptr::null_mut();
    // SAFETY: Locks the freshly created `SAFEARRAY` to copy `size` PIDL bytes.
    if unsafe { SafeArrayAccessData(psa, &raw mut data) }.is_err() || data.is_null() {
        // SAFETY: Releases `psa` if locking failed.
        let _ = unsafe { SafeArrayDestroy(psa) };
        return None;
    }
    // SAFETY: Source PIDL is valid for `size` bytes and destination buffer has `size` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(pidl.cast::<u8>(), data.cast::<u8>(), size as usize);
        let _ = SafeArrayUnaccessData(psa);
    }

    let variant = VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_ARRAY | VT_UI1,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { parray: psa },
            }),
        },
    };
    Some(variant)
}

fn pidl_to_path(target: *const ITEMIDLIST) -> Option<PathBuf> {
    if target.is_null() {
        return None;
    }
    // Prefer `SHGetNameFromIDList(SIGDN_FILESYSPATH)` so long paths (> 260 chars) work too.
    // SAFETY: `target` is a valid absolute PIDL; returned PWSTR is freed with `CoTaskMemFree`.
    if let Ok(pwstr) = unsafe { SHGetNameFromIDList(target, SIGDN_FILESYSPATH) } {
        let converted = unsafe { pwstr.to_string() }.ok().map(PathBuf::from);
        // SAFETY: Frees shell-allocated string buffer.
        unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
        if let Some(path) = converted.filter(|p| !p.as_os_str().is_empty()) {
            return Some(path);
        }
    }

    let mut buf = [0u16; 260];
    // SAFETY: `target` is a valid PIDL and `buf` has length `MAX_PATH`.
    if unsafe { SHGetPathFromIDListW(target, &mut buf) }.as_bool() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len > 0 {
            return Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
        }
    }
    None
}

/// Returns `true` if `pidl` contains at most one `SHITEMID` segment (a relative child PIDL).
fn is_single_segment_pidl(pidl: *const ITEMIDLIST) -> bool {
    if pidl.is_null() {
        return true;
    }
    // SAFETY: Valid `ITEMIDLIST` starts with a `u16` byte length `mkid.cb`; a 0 length terminates.
    unsafe {
        let cb = std::ptr::read_unaligned(pidl.cast::<u16>()) as usize;
        if cb < 2 {
            return true;
        }
        let next_cb = std::ptr::read_unaligned(pidl.cast::<u8>().add(cb).cast::<u16>());
        next_cb == 0
    }
}

/// Resolves an item PIDL (from `SelectItem` / `SelectAndPositionItems`) into an absolute
/// filesystem [`PathBuf`]. Handles both relative child PIDLs (combined against `dir_pidl`)
/// and full absolute PIDLs.
fn resolve_item_pidl(dir_pidl: Option<*const ITEMIDLIST>, item_pidl: *const ITEMIDLIST) -> Option<PathBuf> {
    if item_pidl.is_null() {
        return None;
    }
    if !is_single_segment_pidl(item_pidl)
        && let Some(abs) = pidl_to_path(item_pidl)
    {
        return Some(abs);
    }
    if let Some(parent) = dir_pidl {
        // SAFETY: Combines valid parent and relative child PIDLs; owned via `OwnedPidl`.
        let raw = unsafe { ILCombine(Some(parent), Some(item_pidl)) };
        if !raw.is_null() {
            let combined = OwnedPidl(raw);
            if let Some(path) = pidl_to_path(combined.as_const()) {
                return Some(path);
            }
        }
    }
    pidl_to_path(item_pidl)
}

struct SharedShellState {
    hwnd_raw: isize,
    current_dir: Option<PathBuf>,
    current_pidl: Option<OwnedPidl>,
    ipc_tx: Sender<DockMessage>,
    wake: FinderWakeHandle,
}

impl SharedShellState {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd_raw as *mut c_void)
    }

    fn reveal_child_pidl(&self, item_pidl: *const ITEMIDLIST) {
        let dir_pidl = self.current_pidl.as_ref().map(OwnedPidl::as_const);
        if let Some(path) = resolve_item_pidl(dir_pidl, item_pidl) {
            let _ = self.ipc_tx.send(DockMessage::RevealPath { path });
            self.wake.wake();
        } else if let Some(dir) = self.current_dir.clone() {
            let _ = self.ipc_tx.send(DockMessage::OpenAt { path: dir });
            self.wake.wake();
        }
    }
}

#[implement(IShellView, IFolderView)]
struct MakoShellView {
    state: Arc<Mutex<SharedShellState>>,
}

impl IOleWindow_Impl for MakoShellView_Impl {
    fn GetWindow(&self) -> WinResult<HWND> {
        Ok(self.state.lock().unwrap().hwnd())
    }

    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> WinResult<()> {
        Ok(())
    }
}

impl IShellView_Impl for MakoShellView_Impl {
    fn TranslateAccelerator(&self, _pmsg: *const MSG) -> HRESULT {
        E_NOTIMPL
    }

    fn EnableModeless(&self, _fenable: BOOL) -> WinResult<()> {
        Ok(())
    }

    fn UIActivate(&self, _ustate: u32) -> WinResult<()> {
        Ok(())
    }

    fn Refresh(&self) -> WinResult<()> {
        let state = self.state.lock().unwrap();
        let _ = state.ipc_tx.send(DockMessage::Refresh);
        state.wake.wake();
        Ok(())
    }

    fn CreateViewWindow(
        &self,
        _psvprevious: Ref<IShellView>,
        _pfs: *const FOLDERSETTINGS,
        _psb: Ref<IShellBrowser>,
        _prcview: *const RECT,
    ) -> WinResult<HWND> {
        Err(Error::from(E_NOTIMPL))
    }

    fn DestroyViewWindow(&self) -> WinResult<()> {
        Ok(())
    }

    fn GetCurrentInfo(&self) -> WinResult<FOLDERSETTINGS> {
        Ok(FOLDERSETTINGS::default())
    }

    fn AddPropertySheetPages(
        &self,
        _dwreserved: u32,
        _pfn: LPFNSVADDPROPSHEETPAGE,
        _lparam: LPARAM,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn SaveViewState(&self) -> WinResult<()> {
        Ok(())
    }

    fn SelectItem(&self, pidlitem: *const ITEMIDLIST, uflags: u32) -> WinResult<()> {
        if !pidlitem.is_null() && ((uflags & SVSI_SELECT) != 0 || uflags == 0) {
            self.state.lock().unwrap().reveal_child_pidl(pidlitem);
        }
        Ok(())
    }

    fn GetItemObject(
        &self,
        _uitem: &_SVGIO,
        _riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> WinResult<()> {
        if !ppv.is_null() {
            // SAFETY: Clears out-pointer on error per COM contract.
            unsafe { *ppv = std::ptr::null_mut() };
        }
        Err(Error::from(E_NOTIMPL))
    }
}

impl IFolderView_Impl for MakoShellView_Impl {
    fn GetCurrentViewMode(&self) -> WinResult<u32> {
        Ok(4) // FVM_DETAILS
    }

    fn SetCurrentViewMode(&self, _viewmode: u32) -> WinResult<()> {
        Ok(())
    }

    fn GetFolder(&self, _riid: *const GUID, ppv: *mut *mut c_void) -> WinResult<()> {
        if !ppv.is_null() {
            // SAFETY: Clears out-pointer on error per COM contract.
            unsafe { *ppv = std::ptr::null_mut() };
        }
        Err(Error::from(E_NOTIMPL))
    }

    fn Item(&self, _iitemindex: i32) -> WinResult<*mut ITEMIDLIST> {
        Err(Error::from(E_NOTIMPL))
    }

    fn ItemCount(&self, _uflags: &_SVGIO) -> WinResult<i32> {
        Ok(0)
    }

    fn Items(&self, _uflags: &_SVGIO, _riid: *const GUID, ppv: *mut *mut c_void) -> WinResult<()> {
        if !ppv.is_null() {
            // SAFETY: Clears out-pointer on error per COM contract.
            unsafe { *ppv = std::ptr::null_mut() };
        }
        Err(Error::from(E_NOTIMPL))
    }

    fn GetSelectionMarkedItem(&self) -> WinResult<i32> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetFocusedItem(&self) -> WinResult<i32> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetItemPosition(&self, _pidl: *const ITEMIDLIST) -> WinResult<POINT> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetSpacing(&self, _ppt: *mut POINT) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetDefaultSpacing(&self) -> WinResult<POINT> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetAutoArrange(&self) -> WinResult<()> {
        Ok(())
    }

    fn SelectItem(&self, _iitem: i32, _dwflags: u32) -> WinResult<()> {
        Ok(())
    }

    fn SelectAndPositionItems(
        &self,
        cidl: u32,
        apidl: *const *const ITEMIDLIST,
        _apt: *const POINT,
        dwflags: u32,
    ) -> WinResult<()> {
        if cidl > 0 && !apidl.is_null() && ((dwflags & SVSI_SELECT) != 0 || dwflags == 0) {
            // SAFETY: Caller guarantees `apidl` points to `cidl` item ID list pointers.
            let first = unsafe { *apidl };
            if !first.is_null() {
                self.state.lock().unwrap().reveal_child_pidl(first);
            }
        }
        Ok(())
    }
}

#[implement(IShellBrowser)]
struct MakoShellBrowser {
    state: Arc<Mutex<SharedShellState>>,
}

impl IOleWindow_Impl for MakoShellBrowser_Impl {
    fn GetWindow(&self) -> WinResult<HWND> {
        Ok(self.state.lock().unwrap().hwnd())
    }

    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> WinResult<()> {
        Ok(())
    }
}

impl IShellBrowser_Impl for MakoShellBrowser_Impl {
    fn InsertMenusSB(&self, _hmenushared: HMENU, _lpmenuwidths: *mut OLEMENUGROUPWIDTHS) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn SetMenuSB(&self, _hmenushared: HMENU, _holemenures: isize, _hwndactiveobject: HWND) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn RemoveMenusSB(&self, _hmenushared: HMENU) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn SetStatusTextSB(&self, _pszstatustext: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn EnableModelessSB(&self, _fenable: BOOL) -> WinResult<()> {
        Ok(())
    }

    fn TranslateAcceleratorSB(&self, _pmsg: *const MSG, _wid: u16) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn BrowseObject(&self, pidl: *const ITEMIDLIST, _wflags: u32) -> WinResult<()> {
        if let Some(path) = resolve_item_pidl(None, pidl) {
            let state = self.state.lock().unwrap();
            let _ = state.ipc_tx.send(DockMessage::OpenAt { path });
            state.wake.wake();
            return Ok(());
        }
        Err(Error::from(E_NOTIMPL))
    }

    fn GetViewStateStream(&self, _grfmode: u32) -> WinResult<IStream> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetControlWindow(&self, _id: u32) -> WinResult<HWND> {
        Err(Error::from(E_NOTIMPL))
    }

    fn SendControlMsg(
        &self,
        _id: u32,
        _umsg: u32,
        _wparam: WPARAM,
        _lparam: LPARAM,
        _pret: *mut LRESULT,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn QueryActiveShellView(&self) -> WinResult<IShellView> {
        let view = MakoShellView {
            state: Arc::clone(&self.state),
        };
        Ok(view.into())
    }

    fn OnViewWindowActive(&self, _pshv: Ref<IShellView>) -> WinResult<()> {
        Ok(())
    }

    fn SetToolbarItems(&self, _lpbuttons: *const TBBUTTON, _nbuttons: u32, _uflags: u32) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }
}

#[implement(IWebBrowserApp, IServiceProvider)]
struct MakoShellWindowSite {
    state: Arc<Mutex<SharedShellState>>,
}

impl IWebBrowser_Impl for MakoShellWindowSite_Impl {
    fn GoBack(&self) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GoForward(&self) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GoHome(&self) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GoSearch(&self) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Navigate(
        &self,
        _url: &BSTR,
        _flags: *const VARIANT,
        _targetframename: *const VARIANT,
        _postdata: *const VARIANT,
        _headers: *const VARIANT,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Refresh(&self) -> WinResult<()> {
        let state = self.state.lock().unwrap();
        let _ = state.ipc_tx.send(DockMessage::Refresh);
        state.wake.wake();
        Ok(())
    }

    fn Refresh2(&self, _level: *const VARIANT) -> WinResult<()> {
        self.Refresh()
    }

    fn Stop(&self) -> WinResult<()> {
        Ok(())
    }

    fn Application(&self) -> WinResult<IDispatch> {
        let app: IWebBrowserApp = MakoShellWindowSite {
            state: Arc::clone(&self.state),
        }
        .into();
        app.cast()
    }

    fn Parent(&self) -> WinResult<IDispatch> {
        self.Application()
    }

    fn Container(&self) -> WinResult<IDispatch> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Document(&self) -> WinResult<IDispatch> {
        self.Application()
    }

    fn TopLevelContainer(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }

    fn Type(&self) -> WinResult<BSTR> {
        Ok(BSTR::from("Mako Finder"))
    }

    fn Left(&self) -> WinResult<i32> {
        Ok(0)
    }

    fn SetLeft(&self, _left: i32) -> WinResult<()> {
        Ok(())
    }

    fn Top(&self) -> WinResult<i32> {
        Ok(0)
    }

    fn SetTop(&self, _top: i32) -> WinResult<()> {
        Ok(())
    }

    fn Width(&self) -> WinResult<i32> {
        Ok(0)
    }

    fn SetWidth(&self, _width: i32) -> WinResult<()> {
        Ok(())
    }

    fn Height(&self) -> WinResult<i32> {
        Ok(0)
    }

    fn SetHeight(&self, _height: i32) -> WinResult<()> {
        Ok(())
    }

    fn LocationName(&self) -> WinResult<BSTR> {
        let name = self
            .state
            .lock()
            .unwrap()
            .current_dir
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(BSTR::from(name))
    }

    fn LocationURL(&self) -> WinResult<BSTR> {
        let url = self
            .state
            .lock()
            .unwrap()
            .current_dir
            .as_ref()
            .map(|p| {
                let s = p.to_string_lossy().replace('\\', "/");
                format!("file:///{s}")
            })
            .unwrap_or_default();
        Ok(BSTR::from(url))
    }

    fn Busy(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
}

impl IWebBrowserApp_Impl for MakoShellWindowSite_Impl {
    fn Quit(&self) -> WinResult<()> {
        Ok(())
    }

    fn ClientToWindow(&self, _pcx: *mut i32, _pcy: *mut i32) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn PutProperty(&self, _property: &BSTR, _vtvalue: &VARIANT) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetProperty(&self, _property: &BSTR) -> WinResult<VARIANT> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Name(&self) -> WinResult<BSTR> {
        Ok(BSTR::from("Mako Finder"))
    }

    fn HWND(&self) -> WinResult<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.state.lock().unwrap().hwnd_raw))
    }

    fn FullName(&self) -> WinResult<BSTR> {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(BSTR::from(exe))
    }

    fn Path(&self) -> WinResult<BSTR> {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned()))
            .unwrap_or_default();
        Ok(BSTR::from(dir))
    }

    fn Visible(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }

    fn SetVisible(&self, _value: VARIANT_BOOL) -> WinResult<()> {
        Ok(())
    }

    fn StatusBar(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }

    fn SetStatusBar(&self, _value: VARIANT_BOOL) -> WinResult<()> {
        Ok(())
    }

    fn StatusText(&self) -> WinResult<BSTR> {
        Ok(BSTR::new())
    }

    fn SetStatusText(&self, _statustext: &BSTR) -> WinResult<()> {
        Ok(())
    }

    fn ToolBar(&self) -> WinResult<i32> {
        Ok(0)
    }

    fn SetToolBar(&self, _value: i32) -> WinResult<()> {
        Ok(())
    }

    fn MenuBar(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }

    fn SetMenuBar(&self, _value: VARIANT_BOOL) -> WinResult<()> {
        Ok(())
    }

    fn FullScreen(&self) -> WinResult<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }

    fn SetFullScreen(&self, _bfullscreen: VARIANT_BOOL) -> WinResult<()> {
        Ok(())
    }
}

impl IDispatch_Impl for MakoShellWindowSite_Impl {
    fn GetTypeInfoCount(&self) -> WinResult<u32> {
        Ok(0)
    }

    fn GetTypeInfo(&self, _itinfo: u32, _lcid: u32) -> WinResult<ITypeInfo> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetIDsOfNames(
        &self,
        _riid: *const GUID,
        _rgsznames: *const PCWSTR,
        _cnames: u32,
        _lcid: u32,
        _rgdispid: *mut i32,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Invoke(
        &self,
        _dispidmember: i32,
        _riid: *const GUID,
        _lcid: u32,
        _wflags: DISPATCH_FLAGS,
        _pdispparams: *const DISPPARAMS,
        _pvarresult: *mut VARIANT,
        _pexcepinfo: *mut EXCEPINFO,
        _puargerr: *mut u32,
    ) -> WinResult<()> {
        Err(Error::from(E_NOTIMPL))
    }
}

impl IServiceProvider_Impl for MakoShellWindowSite_Impl {
    fn QueryService(
        &self,
        guidservice: *const GUID,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> WinResult<()> {
        if ppvobject.is_null() {
            return Err(Error::from(E_POINTER));
        }
        // SAFETY: Always initialize COM out-pointer before returning.
        unsafe { *ppvobject = std::ptr::null_mut() };
        if guidservice.is_null() || riid.is_null() {
            return Err(Error::from(E_NOINTERFACE));
        }
        // SAFETY: `guidservice` and `riid` were checked non-null.
        let service = unsafe { *guidservice };
        let iid = unsafe { *riid };
        if service == SID_STopLevelBrowser
            || service == IShellBrowser::IID
            || iid == IShellBrowser::IID
        {
            let browser: IShellBrowser = MakoShellBrowser {
                state: Arc::clone(&self.state),
            }
            .into();
            // SAFETY: Delegates standard `QueryInterface` onto our freshly constructed `IShellBrowser`.
            return unsafe { browser.query(riid, ppvobject) }.ok();
        }
        if iid == IShellView::IID || iid == IFolderView::IID {
            let view: IShellView = MakoShellView {
                state: Arc::clone(&self.state),
            }
            .into();
            // SAFETY: Delegates standard `QueryInterface` onto our freshly constructed `IShellView`.
            return unsafe { view.query(riid, ppvobject) }.ok();
        }
        if iid == IWebBrowserApp::IID || iid == IWebBrowser::IID {
            let site: IWebBrowserApp = MakoShellWindowSite {
                state: Arc::clone(&self.state),
            }
            .into();
            // SAFETY: Delegates standard `QueryInterface` onto our `IWebBrowserApp` site.
            return unsafe { site.query(riid, ppvobject) }.ok();
        }
        Err(Error::from(E_NOINTERFACE))
    }
}

/// RAII registration of Mako Finder in Windows' `IShellWindows` table.
///
/// Must be created and kept on Finder's STA UI thread (where `OleInitialize` is active).
pub struct FinderShellWindow {
    shell_windows: IShellWindows,
    cookie: i32,
    state: Arc<Mutex<SharedShellState>>,
    _site: IDispatch,
}

impl FinderShellWindow {
    /// Registers `hwnd` with `IShellWindows` as an `SWC_BROWSER` window and advertises
    /// `initial_dir` if present. Returns `None` gracefully if Explorer's `ShellWindows` COM
    /// service is unavailable.
    pub(crate) fn register(
        hwnd: HWND,
        initial_dir: Option<&Path>,
        ipc_tx: Sender<DockMessage>,
        wake: FinderWakeHandle,
    ) -> Option<Self> {
        if hwnd.is_invalid() {
            return None;
        }
        // SAFETY: Runs on Finder's STA UI thread where `OleInitGuard` initialized COM.
        let shell_windows: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;

        let state = Arc::new(Mutex::new(SharedShellState {
            hwnd_raw: hwnd.0 as isize,
            current_dir: None,
            current_pidl: None,
            ipc_tx,
            wake,
        }));
        let browser_app: IWebBrowserApp = MakoShellWindowSite {
            state: Arc::clone(&state),
        }
        .into();
        let site: IDispatch = browser_app.cast().ok()?;

        // SAFETY: Registers our `IDispatch` + `IServiceProvider` site for `hwnd` as `SWC_BROWSER`,
        // which is the class `SHOpenFolderAndSelectItems` queries via `IShellWindows::FindWindowSW`.
        let cookie =
            unsafe { shell_windows.Register(&site, hwnd.0 as usize as i32, SWC_BROWSER) }.ok()?;

        let mut host = Self {
            shell_windows,
            cookie,
            state,
            _site: site,
        };
        if let Some(dir) = initial_dir {
            host.set_directory(Some(dir));
        }
        Some(host)
    }

    /// Updates the directory advertised to `IShellWindows` so `SHOpenFolderAndSelectItems`
    /// matches this Finder window immediately when an app reveals a file in `dir`.
    pub fn set_directory(&mut self, dir: Option<&Path>) {
        {
            let st = self.state.lock().unwrap();
            let same = match (&st.current_dir, dir) {
                (Some(cur), Some(next)) => cur.as_os_str().eq_ignore_ascii_case(next.as_os_str()),
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
        }
        let Some(dir) = dir.filter(|p| p.is_dir()) else {
            let mut st = self.state.lock().unwrap();
            st.current_dir = None;
            st.current_pidl = None;
            return;
        };
        let Some(pidl) = OwnedPidl::from_path(dir) else {
            return;
        };
        let Some(var_loc) = pidl_to_variant(pidl.as_const()) else {
            return;
        };
        {
            let mut st = self.state.lock().unwrap();
            st.current_dir = Some(dir.to_path_buf());
            st.current_pidl = Some(pidl);
        }
        // SAFETY: `cookie` was returned by `IShellWindows::Register` and `var_loc` is a valid
        // `VT_ARRAY | VT_UI1` PIDL variant.
        let _ = unsafe { self.shell_windows.OnNavigate(self.cookie, &raw const var_loc) };
    }
}

impl Drop for FinderShellWindow {
    fn drop(&mut self) {
        // SAFETY: Balances `IShellWindows::Register` on the same STA thread.
        let _ = unsafe { self.shell_windows.Revoke(self.cookie) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::Win32::UI::Shell::{ILFindLastID, SHOpenFolderAndSelectItems};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
        PeekMessageW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    use crate::ole_drag::OleInitGuard;

    #[test]
    fn pidl_round_trips_through_variant_and_resolves_child_file_path() {
        let _ole = OleInitGuard::init();
        let temp_dir = std::env::temp_dir();
        let probe_file = temp_dir.join("mako-pidl-probe.txt");
        let _ = std::fs::write(&probe_file, b"ok");

        let dir_pidl = OwnedPidl::from_path(&temp_dir).expect("temp dir pidl");
        let file_pidl = OwnedPidl::from_path(&probe_file).expect("probe file pidl");
        assert!(pidl_to_variant(dir_pidl.as_const()).is_some());

        // SAFETY: `file_pidl` is a valid absolute PIDL; `ILFindLastID` returns its child segment.
        let child = unsafe { ILFindLastID(file_pidl.as_const()) };
        let resolved =
            resolve_item_pidl(Some(dir_pidl.as_const()), child).expect("resolved child path");
        // Windows Shell expands 8.3 short names (e.g. `RUNNER~1` -> `runneradmin`), so compare
        // canonical paths while the probe file still exists on disk.
        let expected = std::fs::canonicalize(&probe_file).expect("canonical probe file");
        let actual = std::fs::canonicalize(&resolved).expect("canonical resolved path");
        let _ = std::fs::remove_file(&probe_file);
        assert_eq!(actual, expected);
    }

    /// Live end-to-end verification on Windows 11: registers a hidden message-only window in
    /// `IShellWindows`, calls real `SHOpenFolderAndSelectItems` from another thread, and asserts
    /// it completes quickly (< 2s) and delivers `DockMessage::RevealPath` for the exact file.
    #[test]
    #[ignore = "exercises live Windows Shell IShellWindows + SHOpenFolderAndSelectItems"]
    fn sh_open_folder_and_select_items_reaches_registered_shell_window_instantly() {
        let _ole = OleInitGuard::init().expect("OLE STA init");
        let temp_dir = std::env::temp_dir().join("mako-shell-win-test");
        let _ = std::fs::create_dir_all(&temp_dir);
        let probe_file = temp_dir.join("target-download.txt");
        std::fs::write(&probe_file, b"hello").expect("write probe file");

        // SAFETY: Creates a hidden message-only window purely as a COM STA host HWND.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("MakoShellWindowTest"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .expect("create hidden HWND");

        let (tx, rx) = mpsc::channel();
        let wake = FinderWakeHandle::noop_for_test();
        let host = FinderShellWindow::register(hwnd, Some(&temp_dir), tx, wake)
            .expect("IShellWindows::Register");

        let dir_for_thread = temp_dir.clone();
        let file_for_thread = probe_file.clone();
        let caller = std::thread::spawn(move || {
            let _ole = OleInitGuard::init();
            let dir_pidl = OwnedPidl::from_path(&dir_for_thread).expect("dir pidl");
            let file_pidl = OwnedPidl::from_path(&file_for_thread).expect("file pidl");
            // SAFETY: `file_pidl` is valid; `ILFindLastID` yields the relative child item.
            let child = unsafe { ILFindLastID(file_pidl.as_const()) } as *const ITEMIDLIST;
            let items = [child];
            let started = Instant::now();
            // SAFETY: Valid folder PIDL and 1-element child PIDL array.
            let res = unsafe {
                SHOpenFolderAndSelectItems(dir_pidl.as_const(), Some(&items), 0)
            };
            (res, started.elapsed())
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut received = None;
        while Instant::now() < deadline {
            let mut msg = MSG::default();
            // SAFETY: Pumps STA COM RPC messages for our registered window.
            while unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
            if let Ok(ipc) = rx.try_recv() {
                received = Some(ipc);
                if caller.is_finished() {
                    break;
                }
            }
            if caller.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let (hr, elapsed) = caller.join().expect("caller thread joined");
        drop(host);
        // SAFETY: Destroys our hidden test HWND.
        let _ = unsafe { DestroyWindow(hwnd) };

        let expected = std::fs::canonicalize(&probe_file).expect("canonical probe file");
        let received_canonical = match &received {
            Some(DockMessage::RevealPath { path }) => std::fs::canonicalize(path).ok(),
            _ => None,
        };
        let _ = std::fs::remove_file(&probe_file);
        let _ = std::fs::remove_dir(&temp_dir);

        assert!(hr.is_ok(), "SHOpenFolderAndSelectItems failed: {hr:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "SHOpenFolderAndSelectItems took too long: {elapsed:?}"
        );
        match received {
            Some(DockMessage::RevealPath { path }) => {
                let actual = received_canonical.unwrap_or(path);
                assert_eq!(actual, expected);
            }
            other => panic!("expected DockMessage::RevealPath, got {other:?}"),
        }
    }
}
