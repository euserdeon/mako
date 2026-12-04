use std::time::{Duration, Instant};

use shell_core::{MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsWindowVisible};
use windows::core::{Interface, PCWSTR, w};

/// Outcome of polling the live DXGI desktop framebuffer behind the Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveCaptureStatus {
    /// New live desktop pixels were copied into `dst_xrgb`.
    Updated,
    /// Nothing intersecting the Dock rect changed since the last frame (0 GPU copies).
    Unchanged,
    /// Duplication session is unavailable or lost (caller should keep wallpaper fallback).
    Unavailable,
}

struct FrameReleaseGuard<'a>(&'a IDXGIOutputDuplication);

impl Drop for FrameReleaseGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Always pairs with a successful `AcquireNextFrame` call on the same interface.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

struct DuplicationSession {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    output_rect: ScreenRect,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    dirty_buf: Vec<RECT>,
    has_initial_frame: bool,
}

/// Real-time Level 2 desktop backdrop via DXGI Desktop Duplication (`IDXGIOutputDuplication`).
///
/// Paired with `WDA_EXCLUDEFROMCAPTURE` on the Dock HWND, this captures **only** the tiny
/// rectangular strip behind the Dock (`CopySubresourceRegion`) in ~0.3–0.8 ms without ever
/// capturing the Dock itself, and consumes ~0% CPU when pixels behind the Dock are static.
pub struct DxgiLiveBackdrop {
    session: Option<DuplicationSession>,
    monitor: MonitorMetrics,
    last_retry: Instant,
    suppress_until: Instant,
}

impl Default for DxgiLiveBackdrop {
    fn default() -> Self {
        Self::new()
    }
}

impl DxgiLiveBackdrop {
    pub fn new() -> Self {
        let past = Instant::now() - Duration::from_secs(10);
        Self {
            session: None,
            monitor: MonitorMetrics::default(),
            last_retry: past,
            suppress_until: past,
        }
    }

    /// Suppresses DXGI readbacks for `duration` (e.g. while a closing context menu fades out).
    pub fn suppress_for(&mut self, duration: Duration) {
        let target = Instant::now() + duration;
        if target > self.suppress_until {
            self.suppress_until = target;
        }
    }

    /// Initializes (or reinitializes) DXGI Desktop Duplication for `monitor`.
    pub fn reset_for_monitor(&mut self, monitor: MonitorMetrics) {
        self.monitor = monitor;
        self.session = create_session_for_monitor(monitor);
        self.last_retry = Instant::now();
    }

    pub fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Captures live desktop pixels behind `rect` into `dst_xrgb` (`0x00RRGGBB`).
    ///
    /// When `force` is `false`, returns `LiveCaptureStatus::Unchanged` immediately if no DWM
    /// dirty region intersected `rect` (zero GPU readback, zero re-render).
    pub fn capture_rect(
        &mut self,
        rect: ScreenRect,
        dst_xrgb: &mut [u32],
        force: bool,
    ) -> LiveCaptureStatus {
        let rw = rect.width.max(0) as u32;
        let rh = rect.height.max(0) as u32;
        if rw == 0 || rh == 0 || dst_xrgb.len() < (rw as usize) * (rh as usize) {
            return LiveCaptureStatus::Unavailable;
        }

        // Avoid capturing transient white Win32/XAML context menus & their ~150ms fade-out over the Dock!
        if is_popup_menu_overlapping(rect) {
            self.suppress_for(Duration::from_millis(240));
            return LiveCaptureStatus::Unchanged;
        }
        if Instant::now() < self.suppress_until {
            return LiveCaptureStatus::Unchanged;
        }

        if self.session.is_none() {
            // Retry session creation at most once per 1.5s to avoid overhead on unsupported setups.
            if self.last_retry.elapsed() < Duration::from_millis(1500) {
                return LiveCaptureStatus::Unavailable;
            }
            self.last_retry = Instant::now();
            self.session = create_session_for_monitor(self.monitor);
        }

        let Some(sess) = self.session.as_mut() else {
            return LiveCaptureStatus::Unavailable;
        };

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let timeout_ms = if !sess.has_initial_frame || force { 8 } else { 0 };
        // SAFETY: Valid COM call on an active `IDXGIOutputDuplication`.
        let acquire_res =
            unsafe { sess.duplication.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource) };

        if let Err(err) = acquire_res {
            if err.code() == DXGI_ERROR_WAIT_TIMEOUT {
                return LiveCaptureStatus::Unchanged;
            }
            if err.code() == DXGI_ERROR_ACCESS_LOST {
                self.session = None;
                self.last_retry = Instant::now();
            }
            return LiveCaptureStatus::Unavailable;
        }

        // Guarantee `ReleaseFrame()` on every exit path.
        let _release_guard = FrameReleaseGuard(&sess.duplication);

        let must_copy = force || !sess.has_initial_frame;
        if !must_copy {
            // Strictly ignore pointer-only updates (`LastPresentTime == 0`): no window/video
            // presented, so copying would stall the GPU and risk baking the cursor into glass!
            if frame_info.LastPresentTime == 0 {
                return LiveCaptureStatus::Unchanged;
            }
            if !dirty_intersects_rect(
                &sess.duplication,
                &mut sess.dirty_buf,
                sess.output_rect,
                frame_info.TotalMetadataBufferSize,
                rect,
            ) {
                return LiveCaptureStatus::Unchanged;
            }
        }

        let Some(res) = resource else {
            return LiveCaptureStatus::Unchanged;
        };
        let Ok(desktop_tex) = res.cast::<ID3D11Texture2D>() else {
            return LiveCaptureStatus::Unavailable;
        };

        // Ensure tiny Dock-sized staging texture exists.
        let need_staging = sess
            .staging
            .as_ref()
            .is_none_or(|(_, sw, sh)| *sw != rw || *sh != rh);
        if need_staging {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: rw,
                Height: rh,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            // SAFETY: Creates a CPU-readable staging texture sized strictly to the Dock rect.
            if unsafe { sess.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_err() {
                return LiveCaptureStatus::Unavailable;
            }
            let Some(tex) = tex else {
                return LiveCaptureStatus::Unavailable;
            };
            sess.staging = Some((tex, rw, rh));
        }

        let Some((ref staging_tex, _, _)) = sess.staging else {
            return LiveCaptureStatus::Unavailable;
        };

        // Clamp requested sub-rect to desktop output bounds.
        let out_w = sess.output_rect.width.max(1);
        let out_h = sess.output_rect.height.max(1);
        let rel_left = (rect.x - sess.output_rect.x).clamp(0, out_w - 1);
        let rel_top = (rect.y - sess.output_rect.y).clamp(0, out_h - 1);
        let rel_right = (rect.right() - sess.output_rect.x).clamp(rel_left + 1, out_w);
        let rel_bottom = (rect.bottom() - sess.output_rect.y).clamp(rel_top + 1, out_h);
        let copy_w = (rel_right - rel_left) as u32;
        let copy_h = (rel_bottom - rel_top) as u32;

        let src_box = D3D11_BOX {
            left: rel_left as u32,
            top: rel_top as u32,
            front: 0,
            right: rel_right as u32,
            bottom: rel_bottom as u32,
            back: 1,
        };

        // SAFETY: `src_box` is strictly clamped within the acquired desktop texture and fits inside `staging_tex`.
        unsafe {
            sess.context.CopySubresourceRegion(
                staging_tex,
                0,
                0,
                0,
                0,
                &desktop_tex,
                0,
                Some(&src_box),
            );
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Maps our staging texture for synchronous CPU readback, always unmapped below.
        if unsafe { sess.context.Map(staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.is_err()
        {
            return LiveCaptureStatus::Unavailable;
        }

        let row_pitch = mapped.RowPitch as usize;
        let src_ptr = mapped.pData.cast::<u8>();
        let dst_w = rw as usize;
        let dst_h = rh as usize;
        let valid_w = (copy_w as usize).min(dst_w);
        let valid_h = (copy_h as usize).min(dst_h);

        for y in 0..valid_h {
            // SAFETY: `y < valid_h <= rh` and `valid_w * 4 <= row_pitch`.
            let src_row = unsafe { std::slice::from_raw_parts(src_ptr.add(y * row_pitch), valid_w * 4) };
            let dst_row = &mut dst_xrgb[y * dst_w..y * dst_w + valid_w];
            for (dst_px, chunk) in dst_row.iter_mut().zip(src_row.chunks_exact(4)) {
                *dst_px = ((chunk[2] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[0] as u32);
            }
            // Clamp rightmost pixels if Dock slightly overhangs monitor edge.
            if valid_w < dst_w && valid_w > 0 {
                let last = dst_xrgb[y * dst_w + valid_w - 1];
                dst_xrgb[y * dst_w + valid_w..y * dst_w + dst_w].fill(last);
            }
        }
        // Clamp bottom rows if Dock shadow extends slightly below bottom monitor edge.
        if valid_h < dst_h && valid_h > 0 {
            let last_row_start = (valid_h - 1) * dst_w;
            for y in valid_h..dst_h {
                dst_xrgb.copy_within(last_row_start..last_row_start + dst_w, y * dst_w);
            }
        }

        // SAFETY: Pairs with the successful `Map` call above.
        unsafe {
            sess.context.Unmap(staging_tex, 0);
        }

        sess.has_initial_frame = true;
        LiveCaptureStatus::Updated
    }
}

fn dirty_intersects_rect(
    duplication: &IDXGIOutputDuplication,
    dirty_buf: &mut Vec<RECT>,
    output_rect: ScreenRect,
    metadata_bytes: u32,
    dock_rect: ScreenRect,
) -> bool {
    if metadata_bytes == 0 {
        return true;
    }
    let rect_size = std::mem::size_of::<RECT>();
    let cap = (metadata_bytes as usize / rect_size).max(1);
    if dirty_buf.len() < cap {
        dirty_buf.resize(cap, RECT::default());
    }

    let mut required_bytes: u32 = 0;
    // SAFETY: Buffer size in bytes matches `dirty_buf`.
    let res = unsafe {
        duplication.GetFrameDirtyRects(
            (dirty_buf.len() * rect_size) as u32,
            dirty_buf.as_mut_ptr(),
            &mut required_bytes,
        )
    };
    if res.is_err() {
        return true;
    }
    let count = (required_bytes as usize) / rect_size;
    if count == 0 {
        // Move-only update or full-frame update without dirty rects: safely re-copy.
        return true;
    }

    let rel_l = dock_rect.x - output_rect.x;
    let rel_t = dock_rect.y - output_rect.y;
    let rel_r = dock_rect.right() - output_rect.x;
    let rel_b = dock_rect.bottom() - output_rect.y;

    for r in &dirty_buf[..count] {
        if r.left < rel_r && r.right > rel_l && r.top < rel_b && r.bottom > rel_t {
            return true;
        }
    }
    false
}

fn create_session_for_monitor(monitor: MonitorMetrics) -> Option<DuplicationSession> {
    // SAFETY: Creates standard DXGI 1.1 factory.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let target_cx = monitor.screen_rect.x + monitor.screen_rect.width / 2;
    let target_cy = monitor.screen_rect.y + monitor.screen_rect.height / 2;

    let mut adapter_idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
        adapter_idx += 1;
        let mut output_idx = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(output_idx) } {
            output_idx += 1;
            let Ok(desc) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            let rc = desc.DesktopCoordinates;
            let contains_target = target_cx >= rc.left
                && target_cx < rc.right
                && target_cy >= rc.top
                && target_cy < rc.bottom;
            if !contains_target {
                continue;
            }

            let Ok(output1) = output.cast::<IDXGIOutput1>() else {
                continue;
            };

            let mut device = None;
            let mut context = None;
            // SAFETY: Creates a hardware D3D11 device bound to the exact adapter owning this output.
            let hr = unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if hr.is_err() {
                continue;
            }
            let (Some(device), Some(context)) = (device, context) else {
                continue;
            };

            // SAFETY: Initiates DWM desktop duplication on the matched output.
            let Ok(duplication) = (unsafe { output1.DuplicateOutput(&device) }) else {
                continue;
            };

            return Some(DuplicationSession {
                device,
                context,
                duplication,
                output_rect: ScreenRect::new(
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                ),
                staging: None,
                dirty_buf: Vec::with_capacity(16),
                has_initial_frame: false,
            });
        }
    }
    None
}

/// Checks if a classic Win32 (`#32768`) or Windows 11 XAML (`Xaml_WindowedPopupClass`) popup menu
/// is currently visible overlapping `dock_rect` so DXGI doesn't bake its white fade-out into glass.
fn is_popup_menu_overlapping(dock_rect: ScreenRect) -> bool {
    for cls in [w!("#32768"), w!("Xaml_WindowedPopupClass")] {
        // SAFETY: Fast read-only `FindWindowW` + visibility/rect check.
        if let Ok(hwnd) = unsafe { FindWindowW(cls, PCWSTR::null()) }
            && !hwnd.is_invalid()
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            let mut rc = RECT::default();
            // SAFETY: Valid `RECT` pointer.
            if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok()
                && rc.left < dock_rect.right()
                && rc.right > dock_rect.x
                && rc.top < dock_rect.bottom()
                && rc.bottom > dock_rect.y
            {
                return true;
            }
        }
    }
    false
}
