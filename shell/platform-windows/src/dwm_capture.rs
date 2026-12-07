use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Composition::Visual;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionDevice, IDCompositionVisual, IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW,
    SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow, TranslateMessage, WDA_NONE,
    WNDCLASSEXW, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Interface, w};
use windows_numerics::Vector2;

use crate::dcomp::DCompContext;
use crate::dock_capture::{
    CaptureOutput, CaptureRegion, CropComparison, CropLane, MAX_CAPTURE_CLIENTS, Shared,
    output_for, publish_crop,
};
use crate::probe_dwm_visual::{DwmPrivateApi, create_interop_compositor};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct WakeEvent(HANDLE);

// SAFETY: A Win32 manual/auto-reset event handle is safe to signal across threads.
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    pub(crate) fn new() -> windows::core::Result<Self> {
        // SAFETY: Creates an unnamed auto-reset event closed in `Drop`.
        let h = unsafe { CreateEventW(None, false, false, None)? };
        Ok(Self(h))
    }

    pub(crate) fn signal(&self) {
        // SAFETY: Valid Win32 event handle owned by this struct.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes event created by `CreateEventW`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) struct StartupLatch {
    result: Mutex<Option<Result<(), String>>>,
    cv: Condvar,
}

impl StartupLatch {
    pub(crate) fn new() -> Self {
        Self {
            result: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn complete(&self, res: Result<(), String>) {
        if let Ok(mut guard) = self.result.lock()
            && guard.is_none()
        {
            *guard = Some(res);
            self.cv.notify_all();
        }
    }

    pub(crate) fn wait(&self) -> Result<(), String> {
        let Ok(mut guard) = self.result.lock() else {
            return Err("DWM capture startup lock poisoned".into());
        };
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        while guard.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("DWM capture startup timed out".into());
            }
            let Ok((next, _)) = self.cv.wait_timeout(guard, remaining) else {
                return Err("DWM capture startup wait failed".into());
            };
            guard = next;
        }
        guard
            .take()
            .unwrap_or_else(|| Err("DWM capture startup missing result".into()))
    }
}

struct RoGuard;
impl RoGuard {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: Balanced with `RoUninitialize` in `Drop` on this worker STA.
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
        // SAFETY: Worker STA owns this dispatcher queue controller.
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
            // SAFETY: Destroys helper host HWND created on this worker thread.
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

struct WgcSession {
    bounds: ScreenRect,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
}

impl Drop for WgcSession {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Non-interactive 1x1 DWM visual host; default handling only.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_host_window(api: &DwmPrivateApi) -> Result<OwnedHwnd, String> {
    // SAFETY: Creates a 1x1 click-through, non-activating, disabled toolwindow host on the
    // capture worker thread so `DwmpUpdateSharedMultiWindowVisual` has a visible destination
    // with zero focus, Alt+Tab, click, or visual interference.
    unsafe {
        let hmod = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = w!("MakoDwmCaptureHost");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hmod.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT,
            class_name,
            w!("Mako Capture Host"),
            WS_POPUP | WS_DISABLED,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hmod.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW host: {e}"))?;

        let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
        let _ = api.set_excluded_from_live_preview(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(OwnedHwnd(hwnd))
    }
}

fn ensure_vram_copy(
    device: &ID3D11Device,
    cache: &mut Option<(u32, u32, ID3D11Texture2D)>,
    src: &ID3D11Texture2D,
) -> Option<ID3D11Texture2D> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Reads texture descriptor of the WGC GPU surface.
    unsafe { src.GetDesc(&mut desc) };
    let needs_alloc = cache
        .as_ref()
        .is_none_or(|(w, h, _)| *w != desc.Width || *h != desc.Height);
    if needs_alloc {
        let mut tex = None;
        let dst_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: desc.SampleDesc,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: Pure GPU VRAM texture (zero CPU access flags, zero readback).
        unsafe { device.CreateTexture2D(&dst_desc, None, Some(&mut tex)) }.ok()?;
        let tex = tex?;
        *cache = Some((desc.Width, desc.Height, tex));
    }
    cache.as_ref().map(|(_, _, tex)| tex.clone())
}

pub(crate) fn dwm_capture_loop(
    adapter: &IDXGIAdapter,
    shared: &Arc<Shared>,
    wake_event: &Arc<WakeEvent>,
    extra_excluded: &[isize],
    startup: &Arc<StartupLatch>,
) {
    let init = (|| -> Result<_, String> {
        let ro = RoGuard::new().map_err(|e| format!("RoInitialize: {e}"))?;
        let dq = DispatcherGuard::new().map_err(|e| format!("DispatcherQueue: {e}"))?;
        let api = DwmPrivateApi::load()?;
        let (device, context) = DCompContext::create_hardware(Some(adapter))
            .ok_or_else(|| "D3D11CreateDevice failed".to_string())?;
        let comparison =
            CropComparison::new(&device).map_err(|e| format!("CropComparison::new: {e}"))?;
        let dxgi_dev: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("IDXGIDevice cast: {e}"))?;
        // SAFETY: Wraps IDXGIDevice into WinRT IDirect3DDevice for WGC frame pool.
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev) }
                .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?
                .cast()
                .map_err(|e| format!("IDirect3DDevice cast: {e}"))?;

        let (compositor, dcomp_dev2) = create_interop_compositor(&dxgi_dev)?;
        let dcomp_dev_ptr: *mut c_void = if let Ok(dev) = compositor.cast::<IDCompositionDevice>() {
            dev.as_raw()
        } else if let Ok(dev) = compositor.cast::<IDCompositionDesktopDevice>() {
            dev.as_raw()
        } else {
            dcomp_dev2.as_raw()
        };

        let host_hwnd = create_host_window(&api)?;
        let mut raw_visual: *mut c_void = std::ptr::null_mut();
        let mut raw_thumb: isize = 0;
        // SAFETY: `host_hwnd` is visible and owned by this worker thread; `dcomp_dev_ptr`
        // stays alive through `compositor`.
        let hr_create = unsafe {
            (api.create_shared_visual)(
                host_hwnd.0,
                dcomp_dev_ptr,
                &mut raw_visual,
                &mut raw_thumb,
            )
        };
        if hr_create.is_err() || raw_visual.is_null() {
            return Err(format!(
                "DwmpCreateSharedMultiWindowVisual failed: hr=0x{:08X}",
                hr_create.0 as u32
            ));
        }
        let thumb = OwnedThumbnail(raw_thumb);
        // SAFETY: Ordinal 163 returns an owning IDCompositionVisual2 pointer.
        let dcomp_visual2: IDCompositionVisual2 =
            unsafe { IDCompositionVisual2::from_raw(raw_visual) };
        let direct_visual: Visual = dcomp_visual2
            .cast()
            .map_err(|e| format!("IDCompositionVisual2 QI -> Visual: {e}"))?;

        let capture_root = compositor
            .CreateContainerVisual()
            .map_err(|e| format!("CreateContainerVisual: {e}"))?;
        if let Err(err) = capture_root
            .Children()
            .and_then(|c| c.InsertAtTop(&direct_visual))
        {
            let root_dc: IDCompositionVisual = capture_root
                .cast()
                .map_err(|e| format!("ContainerVisual QI IDCompositionVisual: {e} ({err})"))?;
            let child_dc: IDCompositionVisual = dcomp_visual2
                .cast()
                .map_err(|e| format!("IDCompositionVisual2 QI IDCompositionVisual: {e}"))?;
            // SAFETY: Both visuals belong to the same InteropCompositor device.
            unsafe { root_dc.AddVisual(&child_dc, false, None) }
                .map_err(|e| format!("IDCompositionVisual::AddVisual: {e}"))?;
        }

        // SAFETY: Attaches the composition tree to our 1x1 visible host HWND.
        let desktop_target = unsafe {
            compositor
                .cast::<ICompositorDesktopInterop>()
                .map_err(|e| format!("ICompositorDesktopInterop: {e}"))?
                .CreateDesktopWindowTarget(host_hwnd.0, true)
                .map_err(|e| format!("CreateDesktopWindowTarget: {e}"))?
        };
        desktop_target
            .SetRoot(&capture_root)
            .map_err(|e| format!("DesktopWindowTarget::SetRoot: {e}"))?;
        // SAFETY: Commits visual tree to DWM.
        unsafe { dcomp_dev2.Commit() }.map_err(|e| format!("Commit: {e}"))?;

        Ok((
            ro,
            dq,
            api,
            device,
            context,
            comparison,
            winrt_device,
            compositor,
            dcomp_dev2,
            host_hwnd,
            thumb,
            direct_visual,
            capture_root,
            desktop_target,
        ))
    })();

    let (
        _ro,
        _dq,
        api,
        device,
        context,
        mut comparison,
        winrt_device,
        _compositor,
        dcomp_dev2,
        host_hwnd,
        thumb,
        direct_visual,
        capture_root,
        _desktop_target,
    ) = match init {
        Ok(state) => {
            startup.complete(Ok(()));
            state
        }
        Err(err) => {
            startup.complete(Err(err));
            return;
        }
    };

    let frame_ready = Arc::new(AtomicBool::new(false));
    let mut wgc: Option<WgcSession> = None;
    let mut active_excluded: Vec<isize> = Vec::new();
    let mut active_refresh_epoch: u64 = 0;
    let mut last_desktop: Option<(u32, u32, ID3D11Texture2D)> = None;
    let mut lanes: [CropLane; MAX_CAPTURE_CLIENTS] = std::array::from_fn(|_| CropLane::default());
    let mut msg = MSG::default();

    loop {
        // Pump any pending WinRT / STA messages on the worker thread.
        // SAFETY: Standard STA message drain on this worker thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let (stop, requests, client_hwnds, refresh_epoch) = {
            let Ok(state) = shared.state.lock() else {
                break;
            };
            (
                state.stop,
                state.requests(),
                state.client_hwnds(),
                state.refresh_epoch,
            )
        };
        if stop {
            break;
        }

        // Build complete exclusion list: 1x1 host + extra excluded (e.g. Dock input HWND) + active clients (Dock + Menu).
        let mut desired_excluded: Vec<isize> = Vec::with_capacity(4 + extra_excluded.len());
        desired_excluded.push(host_hwnd.0.0 as isize);
        for &raw in extra_excluded {
            if raw != 0 && !desired_excluded.contains(&raw) {
                desired_excluded.push(raw);
            }
        }
        for raw in client_hwnds.into_iter().flatten() {
            if raw != 0 && !desired_excluded.contains(&raw) {
                desired_excluded.push(raw);
            }
        }

        if let Some(primary) = requests.into_iter().flatten().next()
            && let Some((_, output)) = output_for(adapter, primary.requested)
        {
            let bounds = output.bounds;
            let need_new_session = wgc.as_ref().is_none_or(|s| s.bounds != bounds);
            let refresh_requested = refresh_epoch != active_refresh_epoch;
            let need_exclude_update =
                need_new_session || refresh_requested || desired_excluded != active_excluded;

            if need_exclude_update {
                let excluded_hwnds: Vec<HWND> = desired_excluded
                    .iter()
                    .map(|&raw| {
                        let h = HWND(raw as *mut c_void);
                        let _ = api.set_excluded_from_live_preview(h, true);
                        h
                    })
                    .collect();
                let _ = capture_root
                    .SetSize(Vector2::new(bounds.width as f32, bounds.height as f32));
                let _ = direct_visual
                    .SetSize(Vector2::new(bounds.width as f32, bounds.height as f32));
                let mut rc_source = RECT {
                    left: bounds.x,
                    top: bounds.y,
                    right: bounds.right(),
                    bottom: bounds.bottom(),
                };
                let mut dst_size = SIZE {
                    cx: bounds.width,
                    cy: bounds.height,
                };
                // SAFETY: Valid thumbnail handle, excluded HWNDs, monitor bounds, dwFlags=1.
                let hr = unsafe {
                    (api.update_shared_visual)(
                        thumb.0,
                        std::ptr::null(),
                        0,
                        excluded_hwnds.as_ptr(),
                        excluded_hwnds.len() as u32,
                        &raw mut rc_source,
                        &raw mut dst_size,
                        1,
                    )
                };
                // SAFETY: Commits exclusion list / Z-order visual refresh to DWM.
                let _ = unsafe { dcomp_dev2.Commit() };
                if hr.is_ok() {
                    active_excluded = desired_excluded;
                    active_refresh_epoch = refresh_epoch;
                }
            }

            if need_new_session {
                wgc = None;
                last_desktop = None;
                for lane in &mut lanes {
                    lane.clear_copied();
                }
                if let Ok(item) = GraphicsCaptureItem::CreateFromVisual(&direct_visual)
                    && let Ok(item_size) = item.Size()
                    && item_size.Width > 0
                    && item_size.Height > 0
                    && let Ok(pool) = Direct3D11CaptureFramePool::CreateFreeThreaded(
                        &winrt_device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        2,
                        item_size,
                    )
                    && let Ok(session) = pool.CreateCaptureSession(&item)
                    && session.SetIsBorderRequired(false).is_ok()
                {
                    let _ = session.SetIsCursorCaptureEnabled(false);
                    let ready_cb = Arc::clone(&frame_ready);
                    let wake_cb = Arc::clone(wake_event);
                    if let Ok(token) = pool.FrameArrived(&TypedEventHandler::<
                        Direct3D11CaptureFramePool,
                        _,
                    >::new(
                        move |_, _| {
                            ready_cb.store(true, Ordering::Release);
                            wake_cb.signal();
                            Ok(())
                        },
                    )) && session.StartCapture().is_ok()
                    {
                        wgc = Some(WgcSession {
                            bounds,
                            pool,
                            session,
                            token,
                        });
                    }
                }
            }
        }

        // Consume latest WGC frame (only when desktop content actually changed -> 0% GPU in idle).
        // Always copy into our owned VRAM `cached` texture BEFORE closing the WGC frame so
        // `lanes[slot].update` never reads from a pool buffer after `frame.Close()`.
        let mut fresh_desktop: Option<(ScreenRect, ID3D11Texture2D)> = None;
        if frame_ready.swap(false, Ordering::AcqRel)
            && let Some(session) = &wgc
        {
            let mut latest_frame = None;
            while let Ok(frame) = session.pool.TryGetNextFrame() {
                if let Some(prev) = latest_frame.replace(frame) {
                    let _ = prev.Close();
                }
            }
            if let Some(frame) = latest_frame {
                if let Ok(surface) = frame.Surface()
                    && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                    && let Ok(tex) = unsafe { access.GetInterface::<ID3D11Texture2D>() }
                    && let Some(cached) = ensure_vram_copy(&device, &mut last_desktop, &tex)
                {
                    // SAFETY: Pure GPU VRAM copy before `frame.Close()` returns the WGC buffer.
                    unsafe { context.CopyResource(&cached, &tex) };
                    fresh_desktop = Some((session.bounds, cached));
                }
                let _ = frame.Close();
            }
        }

        // Crop requested regions on the GPU (using fresh WGC frame if arrived, or cached VRAM copy
        // when a new client/region needs seeding on a completely static desktop).
        if let Some((bounds, tex)) = fresh_desktop {
            let output = CaptureOutput {
                bounds,
                rotation: 0,
            };
            for (slot, request) in requests.into_iter().enumerate() {
                let Some(region) = request.and_then(|r| CaptureRegion::new(r, output)) else {
                    continue;
                };
                if let Ok(Some(frame)) =
                    lanes[slot].update((&device, &context), &tex, region, &mut comparison, None)
                {
                    publish_crop(shared, slot, region.request, frame);
                }
            }
        } else if let (Some(session), Some((_, _, cached))) = (&wgc, &last_desktop) {
            let output = CaptureOutput {
                bounds: session.bounds,
                rotation: 0,
            };
            for (slot, request) in requests.into_iter().enumerate() {
                let Some(region) = request.and_then(|r| CaptureRegion::new(r, output)) else {
                    continue;
                };
                if lanes[slot].needs_seed(region)
                    && let Ok(Some(frame)) = lanes[slot].update(
                        (&device, &context),
                        cached,
                        region,
                        &mut comparison,
                        None,
                    )
                {
                    publish_crop(shared, slot, region.request, frame);
                }
            }
        }

        // Park at 0.00% CPU and 0.00% GPU until a new WGC frame or client change wakes us.
        if !frame_ready.load(Ordering::Acquire) {
            let handles = [wake_event.handle()];
            // SAFETY: `wake_event` stays valid for the lifetime of the loop.
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    INFINITE,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock_capture::{CaptureBackend, CropLock, DockCapture, adapter_for_rect};
    use crate::probe_dwm_visual::set_excluded_from_live_preview;
    use std::sync::atomic::AtomicU32;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect,
        PAINTSTRUCT, UpdateWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, WM_PAINT, WS_EX_TOPMOST,
    };

    static BG_COLORREF: AtomicU32 = AtomicU32::new(0x00FF_B400); // Cyan #00B4FF

    unsafe extern "system" fn test_paint_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Paints test window with color stored in `BG_COLORREF` or `GWLP_USERDATA`.
            unsafe {
                let color = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                ) as u32;
                let cref = if color == 0 {
                    BG_COLORREF.load(Ordering::Acquire)
                } else {
                    color
                };
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    let brush = CreateSolidBrush(COLORREF(cref));
                    let _ = FillRect(hdc, &ps.rcPaint, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn pump(ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut msg = MSG::default();
        while Instant::now() < deadline {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(10) as u32;
                if rem > 0 {
                    MsgWaitForMultipleObjectsEx(None, rem, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }

    fn read_center_rgb(
        device: &ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        crop: &crate::dock_capture::SharedCrop,
        width: u32,
        height: u32,
    ) -> (u8, u8, u8) {
        let tex = crop.open(device).expect("open SharedCrop on reader device");
        let mutex: windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex =
            tex.cast().expect("keyed mutex");
        let _lock = CropLock::acquire(&mutex)
            .expect("acquire mutex")
            .expect("mutex acquired");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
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
        let mut staging = None;
        unsafe {
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .expect("staging");
            let staging = staging.unwrap();
            context.CopyResource(&staging, &tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let cx = (width / 2) as usize;
            let cy = (height / 2) as usize;
            let row = std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add(cy * mapped.RowPitch as usize)
                    .cast::<u32>(),
                desc.Width as usize,
            );
            let px = row[cx];
            context.Unmap(&staging, 0);
            (
                ((px >> 16) & 0xFF) as u8,
                ((px >> 8) & 0xFF) as u8,
                (px & 0xFF) as u8,
            )
        }
    }

    #[test]
    fn dwm_visual_capture_keeps_wda_none_excludes_dock_and_menu_updates_live_and_idles_zero() {
        let Some(adapter) = adapter_for_rect(ScreenRect::new(0, 0, 320, 240)) else {
            return;
        };
        let Some((reader_dev, reader_ctx)) = DCompContext::create_hardware(Some(&adapter)) else {
            return;
        };

        BG_COLORREF.store(0x00FF_B400, Ordering::Release); // #00B4FF cyan
        let (bg, dock, menu) = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let cls = w!("MakoDwmCaptureTestWin");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_paint_proc),
                hInstance: hmod.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let make = |ex, x, y, w, h, color: u32| {
                let hwnd = CreateWindowExW(
                    ex,
                    cls,
                    w!("MakoTest"),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    Some(hmod.into()),
                    None,
                )
                .unwrap();
                windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    color as isize,
                );
                let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(hwnd);
                OwnedHwnd(hwnd)
            };

            let bg = make(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                0,
                0,
                320,
                240,
                0,
            );
            let dock = make(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                60,
                60,
                120,
                80,
                0x00FF_00FF, // magenta
            );
            let menu = make(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                80,
                40,
                100,
                100,
                0x0000_FFFF, // yellow
            );
            (bg, dock, menu)
        };

        assert!(set_excluded_from_live_preview(dock.0, true));
        assert!(set_excluded_from_live_preview(menu.0, true));
        pump(60);

        let Ok(dock_cap) = DockCapture::start_dwm_visual(dock.0, &[], adapter) else {
            // Skip cleanly on OS builds where DWM private ordinals are unavailable.
            return;
        };
        assert_eq!(dock_cap.backend(), CaptureBackend::DwmVisual);
        assert!(dock_cap.source().uses_dwm_visual());

        // (a) Verify BOTH Dock and Menu are in WDA_NONE (affinity == 0, visible to OBS/Lightshot).
        let (mut dock_aff, mut menu_aff) = (u32::MAX, u32::MAX);
        unsafe {
            let _ = GetWindowDisplayAffinity(dock.0, &mut dock_aff);
            let _ = GetWindowDisplayAffinity(menu.0, &mut menu_aff);
        }
        assert_eq!(dock_aff, 0, "Dock must stay in WDA_NONE");
        assert_eq!(menu_aff, 0, "Context Menu must stay in WDA_NONE");

        // Subscribe Context Menu (slot 1) BEFORE requesting so both Dock and Menu are excluded.
        let menu_cap = dock_cap.source().subscribe(menu.0).expect("subscribe menu");
        let dock_roi = ScreenRect::new(60, 60, 120, 80);
        let menu_roi = ScreenRect::new(80, 40, 100, 100);
        dock_cap.request(dock_roi, (128, 96));
        menu_cap.request(menu_roi, (128, 128));

        // (b1) Wait for initial cyan (#00B4FF) crops with ZERO magenta/yellow feedback loop.
        let mut dock_rgb = None;
        let mut menu_rgb = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && (dock_rgb.is_none() || menu_rgb.is_none()) {
            pump(25);
            if dock_rgb.is_none() {
                dock_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        dock_rgb = Some(read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        ));
                    }
                });
            }
            if menu_rgb.is_none() {
                menu_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        menu_rgb = Some(read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        ));
                    }
                });
            }
        }
        assert_eq!(
            dock_rgb,
            Some((0, 180, 255)),
            "Dock crop must show live cyan backdrop with zero magenta feedback"
        );
        assert_eq!(
            menu_rgb,
            Some((0, 180, 255)),
            "Menu crop must show live cyan backdrop with zero yellow/magenta feedback"
        );

        // (b2) Update backdrop live to lime green (#00DC50, COLORREF 0x0050DC00) and confirm live GPU update.
        BG_COLORREF.store(0x0050_DC00, Ordering::Release);
        unsafe {
            let _ = InvalidateRect(Some(bg.0), None, true);
            let _ = UpdateWindow(bg.0);
        }
        let mut updated_rgb = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && updated_rgb.is_none() {
            pump(25);
            dock_cap.with_frame(true, |frame| {
                if let Some(f) = frame {
                    let rgb = read_center_rgb(
                        &reader_dev,
                        &reader_ctx,
                        &f.crop,
                        f.region.width as u32,
                        f.region.height as u32,
                    );
                    if rgb == (0, 220, 80) {
                        updated_rgb = Some(rgb);
                    }
                }
            });
        }
        assert_eq!(
            updated_rgb,
            Some((0, 220, 80)),
            "Live backdrop change must propagate to GPU crop without feedback loop"
        );

        // (c) Static scene idle check: drain any queued update, then confirm 0 new frames over 750ms.
        pump(150);
        let _ = dock_cap.with_frame(true, |_| {});
        let _ = menu_cap.with_frame(true, |_| {});
        let mut idle_wakes = 0u32;
        let idle_end = Instant::now() + Duration::from_millis(750);
        while Instant::now() < idle_end {
            pump(50);
            if dock_cap.with_frame(true, |_| ()).is_some() {
                idle_wakes += 1;
            }
            if menu_cap.with_frame(true, |_| ()).is_some() {
                idle_wakes += 1;
            }
        }
        assert_eq!(
            idle_wakes, 0,
            "Static scene must deliver 0 GPU frames in idle (got {idle_wakes})"
        );
    }
}
