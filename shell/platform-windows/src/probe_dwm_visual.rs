use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Composition::{Compositor, Visual};
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionDevice, IDCompositionDevice2, IDCompositionVisual,
    IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, PAINTSTRUCT,
    UpdateWindow,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
    GetSystemMetrics, GetWindowDisplayAffinity, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow,
    TranslateMessage, WDA_NONE, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, GUID, HRESULT, HSTRING, IInspectable, Interface, PCSTR, s, w};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows_numerics::Vector2;

use crate::logs::{self, Log};

const WCA_EXCLUDED_FROM_LIVEPREVIEW: u32 = 13;
// The windows of the probe are on the screen for about a second, and somebody who just installed
// Sonari or Mako is looking: they are as small as still tells one from another.
const PROBE_WIN_X: i32 = 24;
const PROBE_WIN_Y: i32 = 16;
const PROBE_WIN_W: i32 = 24;
const PROBE_WIN_H: i32 = 24;
const BG_WIN_W: i32 = 64;
const BG_WIN_H: i32 = 48;

/// What a program that answers it is started with, alone, to try the capture and say by how it ends
/// whether it works.
pub(crate) const PROBE_ARG: &str = "--probe-dwm-visual";

/// Whether this program answers [`PROBE_ARG`].
static ANSWERS: AtomicBool = AtomicBool::new(false);

/// Says that this program answers [`PROBE_ARG`], whatever its file is called. The shell always does.
pub(crate) fn answers_probe() {
    ANSWERS.store(true, Ordering::Release);
}

const IID_INTEROP_COMPOSITOR_FACTORY_PARTNER: GUID =
    GUID::from_u128(0x2211_8adf_23f1_4801_bcfa_66cb_f48c_c51b);

type CreateInteropCompositorFn = unsafe extern "system" fn(
    this: *mut c_void,
    rendering_device: *mut c_void,
    callback: *mut c_void,
    riid: *const GUID,
    instance: *mut *mut c_void,
) -> HRESULT;

pub(crate) fn create_interop_compositor(
    dxgi: &IDXGIDevice,
) -> Result<(Compositor, IDCompositionDevice2), String> {
    let class_id = HSTRING::from("Windows.UI.Composition.Compositor");
    // SAFETY: Queries WinRT activation factory for `Windows.UI.Composition.Compositor`.
    let factory: IInspectable = unsafe { RoGetActivationFactory(&class_id) }
        .map_err(|e| format!("Step 2 (RoGetActivationFactory Compositor): {e}"))?;

    let mut partner_raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: Standard COM QueryInterface for `IInteropCompositorFactoryPartner`.
    let hr_qi = unsafe {
        factory.query(&IID_INTEROP_COMPOSITOR_FACTORY_PARTNER, &mut partner_raw)
    };
    if hr_qi.is_err() || partner_raw.is_null() {
        return Err(format!(
            "Step 2 (QI IInteropCompositorFactoryPartner): hr=0x{:08X}",
            hr_qi.0 as u32
        ));
    }

    // SAFETY: `IInteropCompositorFactoryPartner` inherits `IInspectable` (6 slots);
    // slot 6 is `CreateInteropCompositor(IUnknown*, IInteropCompositorPartnerCallback*, REFIID, void**)`.
    let (hr_create, compositor_raw) = unsafe {
        let vtbl = *(partner_raw as *const *const *const c_void);
        let create_fn: CreateInteropCompositorFn = std::mem::transmute(*vtbl.add(6));
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr = create_fn(
            partner_raw,
            dxgi.as_raw(),
            std::ptr::null_mut(),
            &Compositor::IID,
            &mut out,
        );
        // Release our raw `IInteropCompositorFactoryPartner` ref (slot 2 = IUnknown::Release).
        let release_fn: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        release_fn(partner_raw);
        (hr, out)
    };
    if hr_create.is_err() || compositor_raw.is_null() {
        return Err(format!(
            "Step 2 (CreateInteropCompositor): hr=0x{:08X}",
            hr_create.0 as u32
        ));
    }
    // SAFETY: `CreateInteropCompositor` returned an owning `Compositor` pointer.
    let compositor = unsafe { Compositor::from_raw(compositor_raw) };
    let dcomp_dev2: IDCompositionDevice2 = compositor
        .cast()
        .map_err(|e| format!("Step 2 (InteropCompositor QI IDCompositionDevice2): {e}"))?;
    Ok((compositor, dcomp_dev2))
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

pub(crate) type DwmpCreateSharedMultiWindowVisualFn = unsafe extern "system" fn(
    hwnd_destination: HWND,
    p_dcomp_device: *mut c_void,
    pp_visual: *mut *mut c_void,
    ph_thumbnail_id: *mut isize,
) -> HRESULT;

pub(crate) type DwmpUpdateSharedMultiWindowVisualFn = unsafe extern "system" fn(
    h_thumbnail_id: isize,
    phwnds_include: *const HWND,
    chwnds_include: u32,
    phwnds_exclude: *const HWND,
    chwnds_exclude: u32,
    prc_source: *mut RECT,
    p_destination_size: *mut SIZE,
    dw_flags: u32,
) -> HRESULT;

#[derive(Clone, Copy)]
pub(crate) struct DwmPrivateApi {
    pub(crate) create_shared_visual: DwmpCreateSharedMultiWindowVisualFn,
    pub(crate) update_shared_visual: DwmpUpdateSharedMultiWindowVisualFn,
    set_window_composition_attribute: SetWindowCompositionAttributeFn,
}

impl DwmPrivateApi {
    pub(crate) fn load() -> Result<Self, String> {
        static API: OnceLock<Result<DwmPrivateApi, String>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: Dynamic lookup of `dwmapi.dll` ordinals 163/164 and `user32.dll`
            // `SetWindowCompositionAttribute`. Module handles remain loaded for process lifetime.
            unsafe {
                let dwm = LoadLibraryW(w!("dwmapi.dll"))
                    .map_err(|e| format!("LoadLibrary dwmapi.dll: {e}"))?;
                let p163 = GetProcAddress(dwm, PCSTR(163usize as *const u8)).ok_or_else(|| {
                    "ordinal 163 DwmpCreateSharedMultiWindowVisual missing".to_string()
                })?;
                let p164 = GetProcAddress(dwm, PCSTR(164usize as *const u8)).ok_or_else(|| {
                    "ordinal 164 DwmpUpdateSharedMultiWindowVisual missing".to_string()
                })?;
                let user32 = LoadLibraryW(w!("user32.dll"))
                    .map_err(|e| format!("LoadLibrary user32.dll: {e}"))?;
                let p_wca = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))
                    .ok_or_else(|| "SetWindowCompositionAttribute missing".to_string())?;
                Ok(Self {
                    create_shared_visual: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        DwmpCreateSharedMultiWindowVisualFn,
                    >(p163),
                    update_shared_visual: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        DwmpUpdateSharedMultiWindowVisualFn,
                    >(p164),
                    set_window_composition_attribute: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        SetWindowCompositionAttributeFn,
                    >(p_wca),
                })
            }
        })
        .clone()
    }

    pub(crate) fn set_excluded_from_live_preview(&self, hwnd: HWND, exclude: bool) -> bool {
        let mut flag = i32::from(exclude);
        let mut data = WindowCompositionAttribData {
            attrib: WCA_EXCLUDED_FROM_LIVEPREVIEW,
            pv_data: (&raw mut flag).cast(),
            cb_data: std::mem::size_of::<i32>(),
        };
        // SAFETY: `hwnd` is a valid top-level window and `data` points to `flag` on the stack.
        unsafe { (self.set_window_composition_attribute)(hwnd, &mut data).as_bool() }
    }
}

pub(crate) fn set_excluded_from_live_preview(hwnd: HWND, exclude: bool) -> bool {
    DwmPrivateApi::load().is_ok_and(|api| api.set_excluded_from_live_preview(hwnd, exclude))
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROBE_CHILD_TIMEOUT: Duration = Duration::from_secs(6);

/// Returns `<CurrentBuildNumber>.<UBR>` from the Windows registry so any OS cumulative update
/// invalidates the cached probe verdict automatically.
pub(crate) fn current_windows_build_key() -> String {
    let subkey = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let mut build_buf = [0u16; 32];
    let mut build_bytes = std::mem::size_of_val(&build_buf) as u32;
    // SAFETY: Queries standard read-only HKLM OS version strings.
    let build = if unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(build_buf.as_mut_ptr().cast()),
            Some(&mut build_bytes),
        )
    }
    .is_ok()
    {
        let words = (build_bytes as usize / 2).min(build_buf.len());
        let trimmed = build_buf[..words]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(words);
        String::from_utf16_lossy(&build_buf[..trimmed])
    } else {
        "unknown".to_string()
    };

    let mut ubr = 0u32;
    let mut ubr_bytes = std::mem::size_of::<u32>() as u32;
    // SAFETY: Queries standard read-only HKLM UBR DWORD.
    let ubr_ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut ubr).cast()),
            Some(&mut ubr_bytes),
        )
    }
    .is_ok();
    if ubr_ok {
        format!("{build}.{ubr}")
    } else {
        format!("{build}.0")
    }
}

fn probe_cache_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("MakoShell").join("dwm-visual-probe.cache"))
}

const PROBE_CACHE_VERSION: &str = "2";

/// Appends a lightweight diagnostic line to `%APPDATA%\MakoShell\capture.log`, without waiting for
/// it (`logs`).
pub(crate) fn capture_log(msg: &str) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    logs::write(Log::Capture, format!("[{ts}] {msg}\n"));
}

fn read_probe_cache(path: &Path, expected_build: &str) -> Option<bool> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut version = None;
    let mut build = None;
    let mut passed = None;
    for line in raw.lines() {
        if let Some(v) = line.strip_prefix("version=") {
            version = Some(v.trim());
        } else if let Some(v) = line.strip_prefix("build=") {
            build = Some(v.trim());
        } else if let Some(v) = line.strip_prefix("passed=") {
            passed = match v.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
        }
    }
    (version == Some(PROBE_CACHE_VERSION) && build == Some(expected_build)).then_some(passed?)
}

fn write_probe_cache(path: &Path, build: &str, passed: bool) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = format!("version={PROBE_CACHE_VERSION}\nbuild={build}\npassed={passed}\n");
    let _ = std::fs::write(path, body);
}

/// Whether a process of its own got through it. `None` when it could not be tried: only the shell and
/// Sonari know how to, and what another app of Mako's has to do without says nothing of Windows.
fn run_isolated_probe_child() -> Option<bool> {
    let exe = std::env::current_exe().ok()?;
    let is_mako_shell = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("mako-shell"));
    if !is_mako_shell && !ANSWERS.load(Ordering::Acquire) {
        return None;
    }
    let mut child = Command::new(exe)
        .arg(PROBE_ARG)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + PROBE_CHILD_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(false);
            }
        }
    }
}

/// Returns whether the DWM Shared Visual + WGC capture backend is validated on the current
/// Windows build/revision. Caches per `CurrentBuildNumber.UBR` and spawns an isolated
/// `--probe-dwm-visual` child process on first launch or after any Windows Update.
pub(crate) fn dwm_visual_capture_supported() -> (bool, String) {
    static SUPPORTED: OnceLock<(bool, String)> = OnceLock::new();
    SUPPORTED
        .get_or_init(|| {
            let build = current_windows_build_key();
            let cache = probe_cache_path();
            if let Some(path) = cache.as_deref()
                && let Some(cached) = read_probe_cache(path, &build)
            {
                return (
                    cached,
                    format!("cached(build={build}, version={PROBE_CACHE_VERSION}, passed={cached})"),
                );
            }
            let Some(passed) = run_isolated_probe_child() else {
                return (false, format!("not probed yet(build={build})"));
            };
            if let Some(path) = cache.as_deref() {
                write_probe_cache(path, &build, passed);
            }
            (
                passed,
                format!("probed(build={build}, version={PROBE_CACHE_VERSION}, passed={passed})"),
            )
        })
        .clone()
}

/// Keeps the COM/WinRT runtime alive for the rest of the process.
///
/// windows-rs caches agile activation factories (e.g. `IGraphicsCaptureItemStatics`) in
/// process-wide statics. When a worker thread that was the process's last COM apartment calls
/// `RoUninitialize`, COM shuts down and unloads the WinRT DLLs, leaving those cached factories
/// pointing into unmapped code: the next `GraphicsCaptureItem::CreateFromVisual` on a new worker
/// then faults with an access violation. Holding one process-lifetime MTA usage reference
/// (`CoIncrementMTAUsage`, intentionally never released) keeps COM initialized, so every
/// short-lived STA worker can `RoInitialize`/`RoUninitialize` freely and be restarted.
/// Call it before `RoInitialize` on any thread that may be torn down and started again.
pub(crate) fn pin_com_runtime() {
    static PINNED: OnceLock<bool> = OnceLock::new();
    PINNED.get_or_init(|| {
        // SAFETY: Creates the implicit MTA once; the cookie is deliberately leaked so the
        // runtime stays loaded until process exit.
        unsafe { CoIncrementMTAUsage() }.is_ok()
    });
}

pub(crate) struct RoGuard;
impl RoGuard {
    pub(crate) fn new() -> windows::core::Result<Self> {
        pin_com_runtime();
        // SAFETY: Balanced with `RoUninitialize` in `Drop` on this STA thread.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }?;
        Ok(Self)
    }
}
impl Drop for RoGuard {
    fn drop(&mut self) {
        // SAFETY: Balances `RoInitialize` above.
        unsafe { RoUninitialize() };
    }
}

struct DispatcherGuard(Option<DispatcherQueueController>);
impl DispatcherGuard {
    fn new() -> windows::core::Result<Self> {
        if DispatcherQueue::GetForCurrentThread().is_ok() {
            return Ok(Self(None));
        }
        let options = DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        // SAFETY: Current STA owns this dispatcher queue controller.
        Ok(Self(Some(unsafe {
            CreateDispatcherQueueController(options)?
        })))
    }
}
impl Drop for DispatcherGuard {
    fn drop(&mut self) {
        if let Some(ctrl) = self.0.take() {
            let _ = ctrl.ShutdownQueueAsync();
        }
    }
}

struct OwnedHwnd(HWND);
impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Destroys probe window created on this thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

struct OwnedThumbnail(isize);
impl Drop for OwnedThumbnail {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: Unregisters DWM thumbnail handle returned by ordinal 163.
            unsafe {
                let _ = DwmUnregisterThumbnail(self.0);
            }
        }
    }
}

unsafe extern "system" fn bg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: Paints distinct cyan `#00B4FF` (COLORREF `0x00FFB400`) as known backdrop content.
        unsafe {
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                let brush = CreateSolidBrush(COLORREF(0x00FF_B400));
                let rc = RECT {
                    left: 0,
                    top: 0,
                    right: BG_WIN_W,
                    bottom: BG_WIN_H,
                };
                let _ = FillRect(hdc, &rc, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                let _ = EndPaint(hwnd, &ps);
            }
        }
        return LRESULT(0);
    }
    // SAFETY: Standard fallback message handling.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn sentinel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: Paints sentinel magenta `#FF00FF` (COLORREF `0x00FF00FF`) for leak detection.
        unsafe {
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_invalid() {
                let brush = CreateSolidBrush(COLORREF(0x00FF_00FF));
                let rc = RECT {
                    left: 0,
                    top: 0,
                    right: PROBE_WIN_W,
                    bottom: PROBE_WIN_H,
                };
                let _ = FillRect(hdc, &rc, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
                let _ = EndPaint(hwnd, &ps);
            }
        }
        return LRESULT(0);
    }
    // SAFETY: Standard fallback message handling.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn pump_for(duration: Duration, stop_when: impl Fn() -> bool) {
    let deadline = Instant::now() + duration;
    let mut msg = MSG::default();
    while Instant::now() < deadline && !stop_when() {
        // SAFETY: Pumps thread messages briefly while waiting for WGC callbacks.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(25) as u32;
            if remaining > 0 {
                MsgWaitForMultipleObjectsEx(None, remaining, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

#[derive(Default, Clone)]
struct FrameInspection {
    width: u32,
    height: u32,
    non_zero_rgb: u64,
    non_zero_alpha: u64,
    total_pixels: u64,
    mean_luma: f64,
    unique_luma_buckets: usize,
    sentinel_magenta_in_roi: u64,
    roi_pixels: u64,
    roi_mean_rgb: (f64, f64, f64),
}

fn inspect_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src: &ID3D11Texture2D,
) -> windows::core::Result<FrameInspection> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Reads texture descriptor from valid WGC surface texture.
    unsafe { src.GetDesc(&mut desc) };

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: desc.Width,
        Height: desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging: Option<ID3D11Texture2D> = None;
    let mut stats = FrameInspection {
        width: desc.Width,
        height: desc.Height,
        ..Default::default()
    };

    // SAFETY: Diagnostic-only staging copy and CPU map strictly inside `--probe-dwm-visual`.
    unsafe {
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging = staging.ok_or(windows::Win32::Foundation::E_FAIL)?;
        context.CopyResource(&staging, src);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

        let mut luma_sum = 0.0f64;
        let mut buckets = [false; 64];
        let mut roi_r = 0.0f64;
        let mut roi_g = 0.0f64;
        let mut roi_b = 0.0f64;

        let roi_x0 = PROBE_WIN_X.max(0) as u32 + 4;
        let roi_y0 = PROBE_WIN_Y.max(0) as u32 + 4;
        let roi_x1 = ((PROBE_WIN_X + PROBE_WIN_W) as u32)
            .saturating_sub(4)
            .min(desc.Width);
        let roi_y1 = ((PROBE_WIN_Y + PROBE_WIN_H) as u32)
            .saturating_sub(4)
            .min(desc.Height);

        for y in 0..desc.Height {
            let row = std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add(y as usize * mapped.RowPitch as usize)
                    .cast::<u32>(),
                desc.Width as usize,
            );
            for (x_idx, &px) in row.iter().enumerate() {
                let x = x_idx as u32;
                let b = (px & 0xFF) as u8;
                let g = ((px >> 8) & 0xFF) as u8;
                let r = ((px >> 16) & 0xFF) as u8;
                let a = ((px >> 24) & 0xFF) as u8;
                stats.total_pixels += 1;
                if (r | g | b) != 0 {
                    stats.non_zero_rgb += 1;
                }
                if a != 0 {
                    stats.non_zero_alpha += 1;
                }
                let luma = 0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64;
                luma_sum += luma;
                buckets[((luma as usize) >> 2).min(63)] = true;

                if x >= roi_x0 && x < roi_x1 && y >= roi_y0 && y < roi_y1 {
                    stats.roi_pixels += 1;
                    roi_r += r as f64;
                    roi_g += g as f64;
                    roi_b += b as f64;
                    if r >= 245 && g <= 10 && b >= 245 {
                        stats.sentinel_magenta_in_roi += 1;
                    }
                }
            }
        }
        context.Unmap(&staging, 0);

        if stats.total_pixels > 0 {
            stats.mean_luma = luma_sum / stats.total_pixels as f64;
        }
        stats.unique_luma_buckets = buckets.iter().filter(|&&hit| hit).count();
        if stats.roi_pixels > 0 {
            stats.roi_mean_rgb = (
                roi_r / stats.roi_pixels as f64,
                roi_g / stats.roi_pixels as f64,
                roi_b / stats.roi_pixels as f64,
            );
        }
    }
    Ok(stats)
}

/// Isolated diagnostic probe (`--probe-dwm-visual`) evaluating DWM private shared multi-window
/// visuals (ordinals 163/164) bridged into system `Windows.UI.Composition` + WGC `CreateFromVisual`.
pub fn run_probe_dwm_visual() -> Result<(), String> {
    let mut lines: Vec<String> = Vec::new();
    let mut log = |msg: String| {
        eprintln!("[probe-dwm-visual] {msg}");
        lines.push(msg);
    };

    let result = run_probe_inner(&mut log, (0, 0));

    // Also persist the diagnostic trace to `%LOCALAPPDATA%\MakoShell\probe-dwm-visual.log`.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(local).join("MakoShell");
        let _ = std::fs::create_dir_all(&dir);
        let mut content = lines.join("\n");
        content.push('\n');
        match &result {
            Ok(()) => content.push_str("VERDICT: PASS\n"),
            Err(err) => content.push_str(&format!("VERDICT: FAIL ({err})\n")),
        }
        let _ = std::fs::write(dir.join("probe-dwm-visual.log"), content);
    }

    result
}

/// `at` is where on the desktop its windows go.
fn run_probe_inner(log: &mut impl FnMut(String), at: (i32, i32)) -> Result<(), String> {
    let _ro = RoGuard::new().map_err(|e| format!("Step 0 (RoInitialize): {e}"))?;
    let _dq = DispatcherGuard::new().map_err(|e| format!("Step 0 (DispatcherQueue): {e}"))?;

    // Step 1: Resolve dwmapi.dll ordinals 163 & 164 and user32 SetWindowCompositionAttribute.
    // SAFETY: Standard dynamic library and ordinal lookup; signatures verified for Win10/11 x64.
    let (create_visual_fn, update_visual_fn, set_wca_fn) = unsafe {
        let dwm = LoadLibraryW(w!("dwmapi.dll"))
            .map_err(|e| format!("Step 1 (LoadLibrary dwmapi.dll): {e}"))?;
        let p163 = GetProcAddress(dwm, PCSTR(163usize as *const u8))
            .ok_or_else(|| "Step 1 (ordinal 163 DwmpCreateSharedMultiWindowVisual missing)".to_string())?;
        let p164 = GetProcAddress(dwm, PCSTR(164usize as *const u8))
            .ok_or_else(|| "Step 1 (ordinal 164 DwmpUpdateSharedMultiWindowVisual missing)".to_string())?;
        let create_fn: DwmpCreateSharedMultiWindowVisualFn = std::mem::transmute(p163);
        let update_fn: DwmpUpdateSharedMultiWindowVisualFn = std::mem::transmute(p164);

        let user32 = LoadLibraryW(w!("user32.dll"))
            .map_err(|e| format!("Step 1 (LoadLibrary user32.dll): {e}"))?;
        let p_wca = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))
            .ok_or_else(|| "Step 1 (SetWindowCompositionAttribute missing)".to_string())?;
        let wca_fn: SetWindowCompositionAttributeFn = std::mem::transmute(p_wca);
        (create_fn, update_fn, wca_fn)
    };
    log("Step 1 OK: resolved dwmapi ordinals 163 & 164 + SetWindowCompositionAttribute".into());

    // Create non-intrusive windows:
    // - `bg_hwnd`: known cyan (#00B4FF) backdrop window (NOT excluded) so even on a minimal desktop
    //   there is guaranteed real desktop content beneath the sentinel.
    // - `sentinel_hwnd`: topmost magenta (#FF00FF) window in WDA_NONE + WCA_EXCLUDED_FROM_LIVEPREVIEW
    //   + phwndsExclude (must NOT leak into capture).
    // - `host_hwnd`: a WS_EX_NOREDIRECTIONBITMAP host for the DWM shared visual target.
    // SAFETY: Standard Win32 window class & popup creation with WS_EX_NOACTIVATE (zero focus steal).
    let (mon_w, mon_h, _bg_hwnd, bg_raw, sentinel_hwnd, host_hwnd) = unsafe {
        let mon_w = GetSystemMetrics(SM_CXSCREEN).max(320);
        let mon_h = GetSystemMetrics(SM_CYSCREEN).max(240);
        let hmod = GetModuleHandleW(None)
            .map_err(|e| format!("Step 1 (GetModuleHandleW): {e}"))?;
        let bg_class = w!("MakoProbeDwmVisualBackdrop");
        let bg_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(bg_wnd_proc),
            hInstance: hmod.into(),
            lpszClassName: bg_class,
            ..Default::default()
        };
        RegisterClassExW(&bg_wc);

        let class_name = w!("MakoProbeDwmVisualSentinel");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(sentinel_wnd_proc),
            hInstance: hmod.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let bg = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            bg_class,
            w!("MakoProbeBackdrop"),
            WS_POPUP,
            at.0,
            at.1,
            BG_WIN_W,
            BG_WIN_H,
            None,
            None,
            Some(hmod.into()),
            None,
        )
        .map_err(|e| format!("Step 1 (CreateWindowExW backdrop): {e}"))?;
        let _ = ShowWindow(bg, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(bg);

        let sentinel = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name,
            w!("MakoProbeSentinel"),
            WS_POPUP,
            at.0 + PROBE_WIN_X,
            at.1 + PROBE_WIN_Y,
            PROBE_WIN_W,
            PROBE_WIN_H,
            None,
            None,
            Some(hmod.into()),
            None,
        )
        .map_err(|e| format!("Step 1 (CreateWindowExW sentinel): {e}"))?;

        let host = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name,
            w!("MakoProbeHost"),
            WS_POPUP,
            at.0,
            at.1,
            BG_WIN_W,
            BG_WIN_H,
            None,
            None,
            Some(hmod.into()),
            None,
        )
        .map_err(|e| format!("Step 1 (CreateWindowExW host): {e}"))?;

        SetWindowDisplayAffinity(sentinel, WDA_NONE)
            .map_err(|e| format!("Step 1 (SetWindowDisplayAffinity WDA_NONE): {e}"))?;
        let _ = SetWindowDisplayAffinity(host, WDA_NONE);
        let mut affinity = 0u32;
        let _ = GetWindowDisplayAffinity(sentinel, &mut affinity);

        let mut exclude_live = 1i32;
        let mut data = WindowCompositionAttribData {
            attrib: WCA_EXCLUDED_FROM_LIVEPREVIEW,
            pv_data: (&raw mut exclude_live).cast(),
            cb_data: std::mem::size_of::<i32>(),
        };
        let wca_ok = set_wca_fn(sentinel, &mut data).as_bool();
        let _ = set_wca_fn(host, &mut data);
        let _ = ShowWindow(sentinel, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(sentinel);
        let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
        let visible = IsWindowVisible(sentinel).as_bool();
        let host_visible = IsWindowVisible(host).as_bool();
        let bg_visible = IsWindowVisible(bg).as_bool();
        log(format!(
            "Step 1b OK: bg={:?}({bg_visible}) sentinel={:?}({visible}) host={:?}({host_visible}) affinity={affinity} (WDA_NONE=0) WCA_EXCLUDED_FROM_LIVEPREVIEW={wca_ok}, monitor={mon_w}x{mon_h}",
            bg.0, sentinel.0, host.0
        ));
        (
            mon_w,
            mon_h,
            OwnedHwnd(bg),
            bg,
            OwnedHwnd(sentinel),
            OwnedHwnd(host),
        )
    };

    // Let DWM compose the sentinel window once before capturing.
    pump_for(Duration::from_millis(80), || false);

    // Step 2: Create D3D11/DXGI device first, then create system InteropCompositor via
    // IInteropCompositorFactoryPartner so it implements BOTH Compositor and IDCompositionDevice2.
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut d3d_dev: Option<ID3D11Device> = None;
    let mut d3d_ctx: Option<ID3D11DeviceContext> = None;
    // SAFETY: Creates standard hardware BGRA D3D11 device.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_dev),
            None,
            Some(&mut d3d_ctx),
        )
        .map_err(|e| format!("Step 2 (D3D11CreateDevice): {e}"))?;
    }
    let d3d_dev = d3d_dev.ok_or_else(|| "Step 2 (null ID3D11Device)".to_string())?;
    let d3d_ctx = d3d_ctx.ok_or_else(|| "Step 2 (null ID3D11DeviceContext)".to_string())?;
    let dxgi_dev: IDXGIDevice = d3d_dev
        .cast()
        .map_err(|e| format!("Step 2 (IDXGIDevice cast): {e}"))?;

    let (compositor, dcomp_dev2) = create_interop_compositor(&dxgi_dev)?;
    let dcomp_dev_ptr: *mut c_void = if let Ok(dev) = compositor.cast::<IDCompositionDevice>() {
        log("Step 2a OK: InteropCompositor implements IDCompositionDevice & IDCompositionDevice2".into());
        dev.as_raw()
    } else if let Ok(dev) = compositor.cast::<IDCompositionDesktopDevice>() {
        log("Step 2a OK: InteropCompositor implements IDCompositionDesktopDevice & IDCompositionDevice2".into());
        dev.as_raw()
    } else {
        log("Step 2a OK: InteropCompositor implements IDCompositionDevice2".into());
        dcomp_dev2.as_raw()
    };

    let mut raw_visual: *mut c_void = std::ptr::null_mut();
    let mut raw_thumb: isize = 0;
    // SAFETY: `host_hwnd` is visible (1x1 WS_EX_NOREDIRECTIONBITMAP) and owns the DesktopWindowTarget.
    let hr_create = unsafe {
        create_visual_fn(
            host_hwnd.0,
            dcomp_dev_ptr,
            &mut raw_visual,
            &mut raw_thumb,
        )
    };
    if hr_create.is_err() || raw_visual.is_null() {
        return Err(format!(
            "Step 1/2 (DwmpCreateSharedMultiWindowVisual ordinal 163): hr=0x{:08X} visual={:?} thumb={raw_thumb}",
            hr_create.0 as u32, raw_visual
        ));
    }
    let _thumb = OwnedThumbnail(raw_thumb);
    // SAFETY: Ordinal 163 returns an owning COM pointer to an IDCompositionVisual2-compatible visual.
    let dcomp_visual2: IDCompositionVisual2 = unsafe { IDCompositionVisual2::from_raw(raw_visual) };
    // SAFETY: Commit device so DWM registers the newly created shared visual before update.
    let _ = unsafe { dcomp_dev2.Commit() };
    log(format!(
        "Step 2b OK: DwmpCreateSharedMultiWindowVisual(dest=host) succeeded (thumb=0x{raw_thumb:X})"
    ));

    // Step 2c: Build visual tree and attach DesktopWindowTarget BEFORE/AROUND calling ordinal 164.
    let capture_root = compositor
        .CreateContainerVisual()
        .map_err(|e| format!("Step 2d (CreateContainerVisual): {e}"))?;
    capture_root
        .SetSize(Vector2::new(BG_WIN_W as f32, BG_WIN_H as f32))
        .map_err(|e| format!("Step 2d (capture_root.SetSize): {e}"))?;

    let direct_wuc_visual: Option<Visual> = match dcomp_visual2.cast::<Visual>() {
        Ok(v) => {
            let set_sz = v.SetSize(Vector2::new(BG_WIN_W as f32, BG_WIN_H as f32));
            let ins = capture_root.Children().and_then(|c| c.InsertAtTop(&v));
            log(format!(
                "Step 2d OK: IDCompositionVisual2 QI -> Visual succeeded (SetSize={set_sz:?}, InsertAtTop={ins:?})"
            ));
            Some(v)
        }
        Err(direct_err) => {
            let root_dcomp: IDCompositionVisual = capture_root
                .cast()
                .map_err(|e| format!("Step 2d (ContainerVisual QI IDCompositionVisual): {e}"))?;
            let child_dcomp: IDCompositionVisual = dcomp_visual2
                .cast()
                .map_err(|e| format!("Step 2d (IDCompositionVisual2 QI IDCompositionVisual): {e}"))?;
            // SAFETY: Both visuals belong to the same InteropCompositor device.
            unsafe { root_dcomp.AddVisual(&child_dcomp, false, None) }
                .map_err(|e| format!("Step 2d (IDCompositionVisual::AddVisual): {e}"))?;
            log(format!(
                "Step 2d OK: direct QI failed ({direct_err}); inserted via IDCompositionVisual::AddVisual"
            ));
            None
        }
    };

    // Tiny 16x16 green control marker at (0,0) inside capture_root (proves WGC renders our tree).
    if let (Ok(marker), Ok(brush)) = (
        compositor.CreateSpriteVisual(),
        compositor.CreateColorBrushWithColor(windows::UI::Color {
            A: 255,
            R: 0,
            G: 255,
            B: 0,
        }),
    ) {
        let _ = marker.SetSize(Vector2::new(16.0, 16.0));
        let _ = marker.SetBrush(&brush);
        let _ = capture_root.Children().and_then(|c| c.InsertAtTop(&marker));
    }

    // Attach to a desktop window target on the visible host HWND, commit, THEN update ordinal 164.
    // SAFETY: `host_hwnd` belongs to this STA thread.
    let desktop_target = unsafe {
        compositor
            .cast::<ICompositorDesktopInterop>()
            .map_err(|e| format!("Step 2e (ICompositorDesktopInterop): {e}"))?
            .CreateDesktopWindowTarget(host_hwnd.0, true)
            .map_err(|e| format!("Step 2e (CreateDesktopWindowTarget): {e}"))?
    };
    desktop_target
        .SetRoot(&capture_root)
        .map_err(|e| format!("Step 2e (DesktopWindowTarget::SetRoot): {e}"))?;
    // SAFETY: Commits DirectComposition visual tree changes to DWM.
    unsafe { dcomp_dev2.Commit() }
        .map_err(|e| format!("Step 2e (IDCompositionDevice2::Commit): {e}"))?;

    let excluded = [sentinel_hwnd.0, host_hwnd.0];
    let mut rc_source = RECT {
        left: at.0,
        top: at.1,
        right: at.0 + BG_WIN_W,
        bottom: at.1 + BG_WIN_H,
    };
    let mut dst_size = SIZE { cx: BG_WIN_W, cy: BG_WIN_H };
    // SAFETY: Valid thumbnail handle, excluded HWNDs, a ROI covering the sentinel, dwFlags = 1.
    let hr_update = unsafe {
        update_visual_fn(
            raw_thumb,
            std::ptr::null(),
            0,
            excluded.as_ptr(),
            excluded.len() as u32,
            &raw mut rc_source,
            &raw mut dst_size,
            1,
        )
    };
    if hr_update.is_err() {
        return Err(format!(
            "Step 1/2 (DwmpUpdateSharedMultiWindowVisual ordinal 164, dwFlags=1): hr=0x{:08X}",
            hr_update.0 as u32
        ));
    }
    // SAFETY: Commit again after updating the shared multi-window visual.
    let _ = unsafe { dcomp_dev2.Commit() };
    log(format!(
        "Step 2c OK: DwmpUpdateSharedMultiWindowVisual(dwFlags=1) succeeded post-SetRoot, rcSource=({},{},{},{}), dstSize={}x{}",
        rc_source.left, rc_source.top, rc_source.right, rc_source.bottom, dst_size.cx, dst_size.cy
    ));

    // Also test updating with explicit phwndsInclude = all visible top-level windows (minus sentinel/host)
    // in case dwFlags=1 on Build 26300 expects an explicit include list, and compare!
    unsafe extern "system" fn collect_visible(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
            list.push(hwnd);
        }
        BOOL(1)
    }
    let mut visible_hwnds: Vec<HWND> = Vec::new();
    // SAFETY: Enumerates top-level HWNDs synchronously into `visible_hwnds`.
    let enum_res =
        unsafe { EnumWindows(Some(collect_visible), LPARAM((&raw mut visible_hwnds) as isize)) };
    visible_hwnds.retain(|&h| h != sentinel_hwnd.0 && h != host_hwnd.0);
    let fg_hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    let shell_hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetShellWindow() };
    if visible_hwnds.is_empty() {
        for h in [bg_raw, fg_hwnd, shell_hwnd] {
            if !h.is_invalid() && h != sentinel_hwnd.0 && h != host_hwnd.0 {
                visible_hwnds.push(h);
            }
        }
    }
    log(format!(
        "Step 2c info: EnumWindows={enum_res:?} visible={} fg={:?} shell={:?}",
        visible_hwnds.len(),
        fg_hwnd.0,
        shell_hwnd.0
    ));
    pump_for(Duration::from_millis(120), || false);

    // Also test direct CreateFromVisual on `direct_wuc_visual` first if available!
    let _ = (mon_w, mon_h);
    let capture_target_visual: Visual = if let Some(ref v) = direct_wuc_visual {
        v.clone()
    } else {
        capture_root
            .cast()
            .map_err(|e| format!("Step 2f (ContainerVisual -> Visual): {e}"))?
    };
    let item = match GraphicsCaptureItem::CreateFromVisual(&capture_target_visual) {
        Ok(it) => {
            let sz = it.Size().unwrap_or_default();
            log(format!(
                "Step 2f OK: GraphicsCaptureItem::CreateFromVisual(direct_visual) succeeded (item size={}x{})",
                sz.Width, sz.Height
            ));
            it
        }
        Err(direct_err) => {
            log(format!(
                "Step 2f info: CreateFromVisual(direct_visual) failed ({direct_err}); falling back to capture_root"
            ));
            let root_vis: Visual = capture_root
                .cast()
                .map_err(|e| format!("Step 2f (ContainerVisual -> Visual): {e}"))?;
            let it = GraphicsCaptureItem::CreateFromVisual(&root_vis)
                .map_err(|e| format!("Step 2f (CreateFromVisual capture_root): {e}"))?;
            let sz = it.Size().unwrap_or_default();
            log(format!(
                "Step 2f OK: GraphicsCaptureItem::CreateFromVisual(capture_root) succeeded (item size={}x{})",
                sz.Width, sz.Height
            ));
            it
        }
    };

    let item_size = item
        .Size()
        .map_err(|e| format!("Step 3 (item.Size): {e}"))?;
    if item_size.Width <= 0 || item_size.Height <= 0 {
        return Err(format!(
            "Step 3 (GraphicsCaptureItem returned empty size {}x{})",
            item_size.Width, item_size.Height
        ));
    }

    // Step 3: Wrap IDXGIDevice into WinRT IDirect3DDevice + WGC frame pool & session.
    // SAFETY: Standard WinRT interop wrapping IDXGIDevice into IDirect3DDevice.
    let winrt_device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev) }
        .map_err(|e| format!("Step 3 (CreateDirect3D11DeviceFromDXGIDevice): {e}"))?
        .cast()
        .map_err(|e| format!("Step 3 (IDirect3DDevice cast): {e}"))?;

    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item_size,
    )
    .map_err(|e| format!("Step 3 (CreateFreeThreaded): {e}"))?;

    let session = frame_pool
        .CreateCaptureSession(&item)
        .map_err(|e| format!("Step 3 (CreateCaptureSession): {e}"))?;

    let border_res = crate::windows_ten::without_border(&session);
    let border_ok = match &border_res {
        Ok(()) => {
            log("Step 3a OK: GraphicsCaptureSession::SetIsBorderRequired(false) succeeded".into());
            true
        }
        Err(e) => {
            log(format!(
                "Step 3a WARN/FAIL: SetIsBorderRequired(false) returned error: {e}"
            ));
            false
        }
    };
    let _ = session.SetIsCursorCaptureEnabled(false);

    let frame_count = Arc::new(AtomicU32::new(0));
    // Phase-gated inspection: 1 = capture excluded baseline frame, 2 = capture unexcluded control frame, 0 = idle.
    // Avoids missing the negative-control frame on live desktops where >3 frames arrive during the idle window.
    let inspect_phase = Arc::new(AtomicU8::new(1));
    let excluded_insp: Arc<Mutex<Option<FrameInspection>>> = Arc::new(Mutex::new(None));
    let control_insp: Arc<Mutex<Option<FrameInspection>>> = Arc::new(Mutex::new(None));
    let dev_cb = d3d_dev.clone();
    let ctx_cb = d3d_ctx.clone();
    let count_cb = Arc::clone(&frame_count);
    let phase_cb = Arc::clone(&inspect_phase);
    let excl_cb = Arc::clone(&excluded_insp);
    let ctrl_cb = Arc::clone(&control_insp);

    let token = frame_pool
        .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
            move |pool, _| {
                if let Some(pool) = pool.as_ref()
                    && let Ok(frame) = pool.TryGetNextFrame()
                {
                    count_cb.fetch_add(1, Ordering::AcqRel);
                    let phase = phase_cb.load(Ordering::Acquire);
                    if (phase == 1 || phase == 2)
                        && let Ok(surface) = frame.Surface()
                        && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                        && let Ok(tex) = unsafe { access.GetInterface::<ID3D11Texture2D>() }
                        && let Ok(stat) = inspect_texture(&dev_cb, &ctx_cb, &tex)
                    {
                        if phase == 1 {
                            if let Ok(mut guard) = excl_cb.lock() {
                                *guard = Some(stat);
                            }
                            phase_cb.store(0, Ordering::Release);
                        } else if phase == 2 {
                            let saw_magenta = stat.sentinel_magenta_in_roi > 0;
                            if let Ok(mut guard) = ctrl_cb.lock() {
                                *guard = Some(stat);
                            }
                            if saw_magenta {
                                phase_cb.store(0, Ordering::Release);
                            }
                        }
                    }
                    let _ = frame.Close();
                }
                Ok(())
            },
        ))
        .map_err(|e| format!("Step 3 (FrameArrived subscribe): {e}"))?;

    session
        .StartCapture()
        .map_err(|e| format!("Step 3 (StartCapture): {e}"))?;

    // Wait up to 1.5s for the initial excluded frame to be captured and inspected.
    pump_for(Duration::from_millis(1500), || {
        inspect_phase.load(Ordering::Acquire) == 0
    });
    let initial_frames = frame_count.load(Ordering::Acquire);
    if initial_frames == 0 {
        let _ = frame_pool.RemoveFrameArrived(token);
        let _ = session.Close();
        let _ = frame_pool.Close();
        return Err("Step 3 (WGC StartCapture succeeded, but 0 frames arrived within 1500ms)".into());
    }

    // Measure idle frame rate over 500ms after initial frame(s) settle.
    pump_for(Duration::from_millis(150), || false);
    let before_idle = frame_count.load(Ordering::Acquire);
    let t_idle = Instant::now();
    pump_for(Duration::from_millis(500), || false);
    let idle_ms = t_idle.elapsed().as_millis().max(1);
    let after_idle = frame_count.load(Ordering::Acquire);
    let idle_frames = after_idle.saturating_sub(before_idle);
    let idle_fps = idle_frames as f64 * 1000.0 / idle_ms as f64;

    // Negative control: temporarily remove sentinel from phwndsExclude and WCA_EXCLUDED_FROM_LIVEPREVIEW
    // to prove sentinel IS genuinely visible on top of bg_hwnd and that WGC delivers live updates.
    let mut exclude_live_off = 0i32;
    let mut data_off = WindowCompositionAttribData {
        attrib: WCA_EXCLUDED_FROM_LIVEPREVIEW,
        pv_data: (&raw mut exclude_live_off).cast(),
        cb_data: std::mem::size_of::<i32>(),
    };
    let host_only = [host_hwnd.0];
    // SAFETY: Re-enables sentinel in live preview and updates ordinal 164 excluding only host_hwnd.
    unsafe {
        let _ = set_wca_fn(sentinel_hwnd.0, &mut data_off);
        let _ = update_visual_fn(
            raw_thumb,
            std::ptr::null(),
            0,
            host_only.as_ptr(),
            host_only.len() as u32,
            &raw mut rc_source,
            &raw mut dst_size,
            1,
        );
        let _ = dcomp_dev2.Commit();
    }
    inspect_phase.store(2, Ordering::Release);
    pump_for(Duration::from_millis(1000), || {
        inspect_phase.load(Ordering::Acquire) == 0
    });

    let _ = frame_pool.RemoveFrameArrived(token);
    let _ = session.Close();
    let _ = frame_pool.Close();
    drop(desktop_target);

    let excluded_frame = excluded_insp
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Step 3 (frames arrived but excluded ID3D11Texture2D inspection returned no data)".to_string())?;
    let control_frame = control_insp.lock().ok().and_then(|g| g.clone());

    let non_zero_pct = if excluded_frame.total_pixels > 0 {
        excluded_frame.non_zero_rgb as f64 * 100.0 / excluded_frame.total_pixels as f64
    } else {
        0.0
    };
    let alpha_pct = if excluded_frame.total_pixels > 0 {
        excluded_frame.non_zero_alpha as f64 * 100.0 / excluded_frame.total_pixels as f64
    } else {
        0.0
    };
    let has_real_desktop = excluded_frame.non_zero_rgb > 256 && excluded_frame.mean_luma > 1.0;
    let excluded_ok = excluded_frame.sentinel_magenta_in_roi == 0;
    let control_saw_sentinel = control_frame
        .as_ref()
        .is_some_and(|f| f.sentinel_magenta_in_roi > 0);

    log(format!(
        "Step 3b STATS (excluded): frames_before_ctrl={after_idle} tex={}x{} non_zero_rgb={non_zero_pct:.1}% non_zero_alpha={alpha_pct:.1}% mean_luma={:.1} roi_mean_rgb=({:.0},{:.0},{:.0}) sentinel_magenta_leaked={}/{} idle_frames_in_1s={idle_frames} ({idle_fps:.1} fps)",
        excluded_frame.width,
        excluded_frame.height,
        excluded_frame.mean_luma,
        excluded_frame.roi_mean_rgb.0,
        excluded_frame.roi_mean_rgb.1,
        excluded_frame.roi_mean_rgb.2,
        excluded_frame.sentinel_magenta_in_roi,
        excluded_frame.roi_pixels,
    ));
    if let Some(ctrl) = control_frame {
        log(format!(
            "Step 3c CONTROL (unexcluded): roi_mean_rgb=({:.0},{:.0},{:.0}) sentinel_magenta_visible={}/{}",
            ctrl.roi_mean_rgb.0,
            ctrl.roi_mean_rgb.1,
            ctrl.roi_mean_rgb.2,
            ctrl.sentinel_magenta_in_roi,
            ctrl.roi_pixels,
        ));
    }

    if !has_real_desktop {
        return Err(format!(
            "Step 3 (captured texture {}x{} has no real desktop content: non_zero_rgb={non_zero_pct:.1}%, mean_luma={:.1})",
            excluded_frame.width, excluded_frame.height, excluded_frame.mean_luma
        ));
    }
    if !excluded_ok {
        return Err(format!(
            "Step 3 (sentinel WDA_NONE window leaked into capture: {}/{} magenta pixels in ROI)",
            excluded_frame.sentinel_magenta_in_roi, excluded_frame.roi_pixels
        ));
    }
    if !control_saw_sentinel {
        return Err(
            "Step 3 (negative control failed: unexcluded sentinel magenta was not seen in ROI)"
                .into(),
        );
    }
    if !border_ok {
        return Err(format!(
            "Step 3 (SetIsBorderRequired(false) failed: {:?})",
            border_res.err()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_cache_matches_current_build_and_invalidates_on_os_update() {
        let key = current_windows_build_key();
        assert!(key.contains('.'), "expected build.ubr format, got {key}");
        let mut path = std::env::temp_dir();
        path.push(format!("mako-probe-cache-{}.tmp", std::process::id()));
        write_probe_cache(&path, &key, true);
        assert_eq!(read_probe_cache(&path, &key), Some(true));
        assert_eq!(read_probe_cache(&path, "99999.1"), None);
        write_probe_cache(&path, &key, false);
        assert_eq!(read_probe_cache(&path, &key), Some(false));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn only_a_program_that_answers_the_probe_is_started_for_it() {
        // This one is a test program: it would run all the tests again.
        assert_eq!(run_isolated_probe_child(), None);
    }

    /// Shows the probe's little windows for a second, on the display furthest to the left that is
    /// not the main one: `cargo test -p platform-windows --lib the_probe_passes_here -- --ignored`.
    #[test]
    #[ignore = "shows windows"]
    fn the_probe_passes_here() {
        let Some(display) = crate::dpi::all_monitors_metrics()
            .into_iter()
            .filter(|monitor| !monitor.is_primary)
            .min_by_key(|monitor| monitor.metrics.screen_rect.x)
        else {
            eprintln!("there is no second display");
            return;
        };
        let at = (display.metrics.screen_rect.x, display.metrics.screen_rect.y);
        let mut said = Vec::new();
        let passed = run_probe_inner(&mut |line| said.push(line), at);
        assert!(passed.is_ok(), "{passed:?} at {at:?}: {said:#?}");
        println!("{said:#?}");
    }
}
