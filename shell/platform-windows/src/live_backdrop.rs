use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    DXGI_OUTDUPL_MOVE_RECT, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowRect, IsWindowVisible, PostMessageW,
};
use windows::core::{Interface, PCWSTR, w};

/// Custom Win32 message posted (coalesced) to the Dock HWND the instant DWM presents a new
/// desktop frame intersecting the Dock strip — matches exact monitor FPS (60/120/144 Hz) with
/// 0% CPU when idle.
pub const WM_APP_LIVE_FRAME: u32 = 0x8000 + 30;

/// Height (in physical pixels) of the cached bottom live desktop strip covering the glass pill.
const LIVE_STRIP_HEIGHT: i32 = 116;

/// Outcome of an explicit live backdrop query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveCaptureStatus {
    Updated,
    Unchanged,
    Unavailable,
}

struct FrameReleaseGuard<'a>(&'a IDXGIOutputDuplication);

impl Drop for FrameReleaseGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Always pairs with a successful `AcquireNextFrame` call on the same interface.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

struct GdiStripCapture {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *const u32,
    width: u32,
    height: u32,
}

impl GdiStripCapture {
    fn new(width: u32, height: u32) -> Option<Self> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a screen-compatible memory DC for `BitBlt`.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a 32-bit BGRA DIB section owned until `Drop`.
        let Ok(bitmap) =
            (unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) })
        else {
            // SAFETY: Clean up `mem_dc` on failure.
            let _ = unsafe { DeleteDC(mem_dc) };
            return None;
        };
        if raw_bits.is_null() {
            // SAFETY: Clean up created GDI handles.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return None;
        }
        // SAFETY: Selects DIB into `mem_dc`; restored in `Drop`.
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
        Some(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: raw_bits.cast::<u32>(),
            width: w,
            height: h,
        })
    }

    fn capture_strip(&self, strip_rect: ScreenRect, dst_xrgb: &mut [u32]) -> LiveCaptureStatus {
        let len = (self.width as usize) * (self.height as usize);
        if dst_xrgb.len() < len {
            return LiveCaptureStatus::Unavailable;
        }
        // SAFETY: Acquires screen DC, always released before returning.
        let screen_dc = unsafe { GetDC(None) };
        if screen_dc.is_invalid() {
            return LiveCaptureStatus::Unavailable;
        }
        // SAFETY: Copies live composed screen strip (`WDA_EXCLUDEFROMCAPTURE` hides our Dock).
        let ok = unsafe {
            BitBlt(
                self.mem_dc,
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(screen_dc),
                strip_rect.x,
                strip_rect.y,
                SRCCOPY | CAPTUREBLT,
            )
        }
        .is_ok();
        // SAFETY: Releases screen DC acquired above.
        unsafe {
            let _ = ReleaseDC(None, screen_dc);
        }
        if !ok {
            return LiveCaptureStatus::Unavailable;
        }

        // SAFETY: `self.bits` points to `len` valid 32-bit BGRA pixels in our top-down DIB.
        let src = unsafe { std::slice::from_raw_parts(self.bits, len) };
        let mut changed = false;
        for (dst_px, &raw) in dst_xrgb[..len].iter_mut().zip(src.iter()) {
            let rgb = raw & 0x00FF_FFFF;
            if *dst_px != rgb {
                *dst_px = rgb;
                changed = true;
            }
        }
        if changed {
            LiveCaptureStatus::Updated
        } else {
            LiveCaptureStatus::Unchanged
        }
    }
}

impl Drop for GdiStripCapture {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object and frees DIB + memory DC.
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

/// Snapshot of live DXGI capture worker performance metrics since the last read.
#[derive(Debug, Clone, Copy, Default)]
pub struct DxgiLiveStats {
    pub dxgi_active: bool,
    pub captured_frames: u64,
    pub copy_us_sum: u64,
    pub dropped_coalesced: u64,
}

struct DuplicationSession {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    output_rect: ScreenRect,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    dirty_buf: Vec<RECT>,
    move_buf: Vec<DXGI_OUTDUPL_MOVE_RECT>,
    has_initial_frame: bool,
}

struct StripState {
    monitor: MonitorMetrics,
    strip_rect: ScreenRect,
    dock_rect: ScreenRect,
    strip_pixels: Vec<u32>,
    has_live_strip: bool,
    suppress_until: Instant,
}

struct SharedLiveState {
    stop: AtomicBool,
    frame_pending: AtomicBool,
    dxgi_active: AtomicBool,
    monitor_gen: AtomicU64,
    notify_hwnd: AtomicIsize,
    stat_frames: AtomicU64,
    stat_copy_us: AtomicU64,
    stat_dropped: AtomicU64,
    inner: Mutex<StripState>,
}

/// Kernel-blocked DWM-VSync live desktop backdrop behind the Dock.
///
/// Runs a lightweight 64 KB-stack worker thread calling `IDXGIOutputDuplication::AcquireNextFrame(120)`:
/// - **Static screen**: blocks inside the Windows kernel (`0.00%` CPU, zero timers!).
/// - **Video / scrolling / dragging windows behind Dock**: wakes the exact microsecond DWM presents
///   at native monitor refresh rate (**60 / 120 / 144 Hz 1:1**), copies only the compact bottom strip,
///   and posts a single coalesced `WM_APP_LIVE_FRAME` to the UI thread.
/// - **Startup & no-DXGI fallback**: seeds Frame #0 immediately via live GDI `BitBlt(SRCCOPY|CAPTUREBLT)`
///   (excluding our Dock via `WDA_EXCLUDEFROMCAPTURE`) so the Dock never falls back to static wallpaper.
pub struct DxgiLiveBackdrop {
    shared: Arc<SharedLiveState>,
    worker: Option<JoinHandle<()>>,
}

impl Default for DxgiLiveBackdrop {
    fn default() -> Self {
        Self::new()
    }
}

impl DxgiLiveBackdrop {
    pub fn new() -> Self {
        let past = Instant::now() - Duration::from_secs(10);
        let shared = Arc::new(SharedLiveState {
            stop: AtomicBool::new(false),
            frame_pending: AtomicBool::new(false),
            dxgi_active: AtomicBool::new(false),
            monitor_gen: AtomicU64::new(0),
            notify_hwnd: AtomicIsize::new(0),
            stat_frames: AtomicU64::new(0),
            stat_copy_us: AtomicU64::new(0),
            stat_dropped: AtomicU64::new(0),
            inner: Mutex::new(StripState {
                monitor: MonitorMetrics::default(),
                strip_rect: ScreenRect::default(),
                dock_rect: ScreenRect::default(),
                strip_pixels: Vec::new(),
                has_live_strip: false,
                suppress_until: past,
            }),
        });
        Self {
            shared,
            worker: None,
        }
    }

    /// Starts (or reconfigures) the VSync-synced live backdrop worker for `monitor` and seeds Frame #0.
    pub fn start(&mut self, notify_hwnd: HWND, monitor: MonitorMetrics, dock_rect: ScreenRect) {
        self.shared
            .notify_hwnd
            .store(notify_hwnd.0 as isize, Ordering::Release);
        self.reset_for_monitor(monitor, dock_rect);

        if self.worker.is_none() {
            let shared_bg = Arc::clone(&self.shared);
            self.worker = std::thread::Builder::new()
                .name("mako-dxgi-vsync".to_string())
                .stack_size(512 * 1024)
                .spawn(move || dxgi_worker_loop(shared_bg))
                .ok();
        }
    }

    /// Reconfigures strip geometry for a monitor change and seeds live screen pixels immediately.
    pub fn reset_for_monitor(&mut self, monitor: MonitorMetrics, dock_rect: ScreenRect) {
        let sw = monitor.screen_rect.width.max(1);
        let sh = LIVE_STRIP_HEIGHT.min(monitor.screen_rect.height.max(1));
        let strip_rect = ScreenRect::new(
            monitor.screen_rect.x,
            monitor.screen_rect.bottom() - sh,
            sw,
            sh,
        );

        let mut seeded = vec![0u32; (sw as usize) * (sh as usize)];
        let has_live = GdiStripCapture::new(sw as u32, sh as u32).is_some_and(|gdi| {
            gdi.capture_strip(strip_rect, &mut seeded) != LiveCaptureStatus::Unavailable
        });

        if let Ok(mut st) = self.shared.inner.lock() {
            st.monitor = monitor;
            st.strip_rect = strip_rect;
            st.dock_rect = dock_rect;
            st.strip_pixels = seeded;
            st.has_live_strip = has_live;
        }
        self.shared.monitor_gen.fetch_add(1, Ordering::Release);
    }

    pub fn set_dock_rect(&self, dock_rect: ScreenRect) {
        if let Ok(mut st) = self.shared.inner.lock() {
            st.dock_rect = dock_rect;
        }
    }

    /// Suppresses live readbacks for `duration` (e.g. while a closing context menu fades out).
    pub fn suppress_for(&self, duration: Duration) {
        let target = Instant::now() + duration;
        if let Ok(mut st) = self.shared.inner.lock()
            && target > st.suppress_until
        {
            st.suppress_until = target;
        }
    }

    pub fn is_dxgi_active(&self) -> bool {
        self.shared.dxgi_active.load(Ordering::Relaxed)
    }

    pub fn take_stats(&self) -> DxgiLiveStats {
        DxgiLiveStats {
            dxgi_active: self.shared.dxgi_active.load(Ordering::Relaxed),
            captured_frames: self.shared.stat_frames.swap(0, Ordering::Relaxed),
            copy_us_sum: self.shared.stat_copy_us.swap(0, Ordering::Relaxed),
            dropped_coalesced: self.shared.stat_dropped.swap(0, Ordering::Relaxed),
        }
    }

    pub fn has_live_strip(&self) -> bool {
        self.shared
            .inner
            .lock()
            .is_ok_and(|st| st.has_live_strip)
    }

    /// Fills the requested BGRA frame. Missing capture data is transparent until a live sample arrives.
    pub fn consume_frame_rect(&self, rect: ScreenRect, dst_bgra: &mut [u32]) -> bool {
        self.shared.frame_pending.store(false, Ordering::Release);
        let total = (rect.width.max(0) as usize).saturating_mul(rect.height.max(0) as usize);
        let Some(frame) = dst_bgra.get_mut(..total).filter(|frame| !frame.is_empty()) else {
            return false;
        };
        if self.sample_cached_rect(rect, frame) {
            for pixel in frame {
                *pixel |= 0xFF00_0000;
            }
        } else {
            frame.fill(0);
        }
        true
    }

    /// Slices `rect` out of the cached live bottom strip into `dst_xrgb` (~0.03 ms, zero allocs).
    pub fn sample_cached_rect(&self, rect: ScreenRect, dst_xrgb: &mut [u32]) -> bool {
        let Ok(st) = self.shared.inner.lock() else {
            return false;
        };
        if !st.has_live_strip || st.strip_rect.is_empty() {
            return false;
        }
        let rw = rect.width.max(0) as usize;
        let rh = rect.height.max(0) as usize;
        if rw == 0 || rh == 0 || dst_xrgb.len() < rw * rh {
            return false;
        }
        let sw = st.strip_rect.width as usize;
        let sh = st.strip_rect.height as usize;
        if st.strip_pixels.len() < sw * sh {
            return false;
        }
        let max_sx = (sw - 1) as i32;
        let max_sy = (sh - 1) as i32;

        for dy in 0..rh {
            let sy = (rect.y + dy as i32 - st.strip_rect.y).clamp(0, max_sy) as usize;
            let src_row = &st.strip_pixels[sy * sw..(sy + 1) * sw];
            let dst_row = &mut dst_xrgb[dy * rw..(dy + 1) * rw];
            let start_sx = rect.x - st.strip_rect.x;
            if start_sx >= 0 && (start_sx as usize) + rw <= sw {
                let s0 = start_sx as usize;
                dst_row.copy_from_slice(&src_row[s0..s0 + rw]);
            } else {
                for (dx, dst_px) in dst_row.iter_mut().enumerate() {
                    let sx = (start_sx + dx as i32).clamp(0, max_sx) as usize;
                    *dst_px = src_row[sx];
                }
            }
        }
        true
    }
}

impl Drop for DxgiLiveBackdrop {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.notify_hwnd.store(0, Ordering::Release);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

fn post_live_frame(shared: &SharedLiveState) {
    // Coalesce notifications: only post if UI hasn't consumed the previous notification yet.
    if shared
        .frame_pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let raw = shared.notify_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Posts a lightweight app message to our own Dock window.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_LIVE_FRAME, WPARAM(0), LPARAM(0)) };
        }
    } else {
        shared.stat_dropped.fetch_add(1, Ordering::Relaxed);
    }
}

fn dxgi_worker_loop(shared: Arc<SharedLiveState>) {
    // Prioritize VSync wakeup so DWM frame notifications aren't delayed behind background tasks
    // (thread sleeps in kernel `AcquireNextFrame` at 0% CPU whenever the desktop is static).
    // SAFETY: Standard Win32 thread priority call on the current worker thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }

    let mut session: Option<DuplicationSession> = None;
    let mut gdi_fallback: Option<GdiStripCapture> = None;
    let mut seen_gen: u64 = u64::MAX;
    let mut last_dxgi_retry = Instant::now() - Duration::from_secs(10);
    let mut last_popup_check = Instant::now() - Duration::from_secs(1);
    let mut popup_overlapping = false;
    let mut gdi_idle_streak: u32 = 0;

    while !shared.stop.load(Ordering::Acquire) {
        let cur_gen = shared.monitor_gen.load(Ordering::Acquire);
        let (monitor, strip_rect, dock_rect, suppress_until) = match shared.inner.lock() {
            Ok(st) => (st.monitor, st.strip_rect, st.dock_rect, st.suppress_until),
            Err(_) => break,
        };

        if cur_gen != seen_gen {
            seen_gen = cur_gen;
            session = create_session_for_monitor(monitor);
            shared
                .dxgi_active
                .store(session.is_some(), Ordering::Relaxed);
            if session.is_some() {
                gdi_fallback = None;
            }
            last_dxgi_retry = Instant::now();
        }

        if strip_rect.is_empty() {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }

        // Retry DXGI periodically if unavailable (e.g. after fullscreen game / UAC / RDP switch).
        if session.is_none() && last_dxgi_retry.elapsed() >= Duration::from_millis(1500) {
            last_dxgi_retry = Instant::now();
            session = create_session_for_monitor(monitor);
            shared
                .dxgi_active
                .store(session.is_some(), Ordering::Relaxed);
            if session.is_some() {
                gdi_fallback = None;
            }
        }

        if let Some(ref mut sess) = session {
            // Kernel-blocked VSync wait (100ms timeout for clean shutdown, 0.00% idle CPU!).
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            // SAFETY: Valid COM call owned exclusively by this worker thread.
            let res =
                unsafe { sess.duplication.AcquireNextFrame(100, &mut frame_info, &mut resource) };

            match res {
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                Err(err) if err.code() == DXGI_ERROR_ACCESS_LOST => {
                    session = None;
                    shared.dxgi_active.store(false, Ordering::Relaxed);
                    last_dxgi_retry = Instant::now();
                    continue;
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Ok(()) => {}
            }

            let _release_guard = FrameReleaseGuard(&sess.duplication);

            let now = Instant::now();
            if last_popup_check.elapsed() >= Duration::from_millis(45) {
                last_popup_check = now;
                popup_overlapping = is_popup_menu_overlapping(strip_rect);
            }
            if now < suppress_until || popup_overlapping {
                continue;
            }

            let must_copy = !sess.has_initial_frame;
            if !must_copy {
                if frame_info.LastPresentTime == 0 {
                    continue;
                }
                let check_rect = if !dock_rect.is_empty() {
                    dock_rect
                } else {
                    strip_rect
                };
                if !frame_intersects_rect(
                    &sess.duplication,
                    &mut sess.dirty_buf,
                    &mut sess.move_buf,
                    sess.output_rect,
                    frame_info.TotalMetadataBufferSize,
                    check_rect,
                ) {
                    continue;
                }
            }

            let Some(res) = resource else {
                continue;
            };
            let Ok(desktop_tex) = res.cast::<ID3D11Texture2D>() else {
                continue;
            };

            // On first frame copy full bottom strip; on live 120 Hz updates copy ONLY the tight
            // Dock span (+32px margin) so GPU copy + Map stays ~0.2 ms with ZERO mutex contention!
            let copy_rect = if must_copy || dock_rect.is_empty() {
                strip_rect
            } else {
                let pad = 32;
                let lx = (dock_rect.x - pad).max(strip_rect.x);
                let rx = (dock_rect.right() + pad).min(strip_rect.right());
                ScreenRect::new(lx, strip_rect.y, (rx - lx).max(1), strip_rect.height)
            };

            // Perform GPU CopySubresourceRegion + Map WITHOUT holding `shared.inner` lock!
            let t_copy = Instant::now();
            let updated = copy_dxgi_subrect_lock_free(
                &sess.device,
                &sess.context,
                &mut sess.staging,
                sess.output_rect,
                &desktop_tex,
                copy_rect,
                strip_rect,
                &shared.inner,
            );

            if updated {
                shared.stat_frames.fetch_add(1, Ordering::Relaxed);
                shared
                    .stat_copy_us
                    .fetch_add(t_copy.elapsed().as_micros() as u64, Ordering::Relaxed);
                sess.has_initial_frame = true;
                post_live_frame(&shared);
            }
        } else {
            // DXGI unavailable (e.g. Optimus laptop / RDP): adaptive GDI BitBlt
            // (~60 FPS while active, backing off to 120ms when pixels behind Dock are static).
            let sleep_ms = if gdi_idle_streak >= 4 { 120 } else { 16 };
            std::thread::sleep(Duration::from_millis(sleep_ms));
            if Instant::now() < suppress_until || is_popup_menu_overlapping(strip_rect) {
                continue;
            }
            let sw = strip_rect.width.max(1) as u32;
            let sh = strip_rect.height.max(1) as u32;
            let need_gdi = gdi_fallback
                .as_ref()
                .is_none_or(|g| g.width != sw || g.height != sh);
            if need_gdi {
                gdi_fallback = GdiStripCapture::new(sw, sh);
            }
            if let Some(ref gdi) = gdi_fallback {
                let mut changed = false;
                if let Ok(mut st) = shared.inner.lock()
                    && st.strip_rect == strip_rect
                {
                    let status = gdi.capture_strip(strip_rect, &mut st.strip_pixels);
                    if status != LiveCaptureStatus::Unavailable {
                        changed = status == LiveCaptureStatus::Updated || !st.has_live_strip;
                        st.has_live_strip = true;
                    }
                }
                if changed {
                    gdi_idle_streak = 0;
                    post_live_frame(&shared);
                } else {
                    gdi_idle_streak = gdi_idle_streak.saturating_add(1);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_dxgi_subrect_lock_free(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    staging: &mut Option<(ID3D11Texture2D, u32, u32)>,
    output_rect: ScreenRect,
    desktop_tex: &ID3D11Texture2D,
    copy_rect: ScreenRect,
    strip_rect: ScreenRect,
    inner: &Mutex<StripState>,
) -> bool {
    let rw = copy_rect.width.max(0) as u32;
    let rh = copy_rect.height.max(0) as u32;
    let sw = strip_rect.width.max(0) as usize;
    let sh = strip_rect.height.max(0) as usize;
    if rw == 0 || rh == 0 || sw == 0 || sh == 0 {
        return false;
    }

    let need_staging = staging
        .as_ref()
        .is_none_or(|(_, st_w, st_h)| *st_w < rw || *st_h != rh);
    if need_staging {
        let alloc_w = rw.max(output_rect.width.clamp(1, 1920) as u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: alloc_w,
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
        // SAFETY: Creates a CPU-readable staging texture sized strictly to the compact bottom strip.
        if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_err() {
            return false;
        }
        let Some(tex) = tex else {
            return false;
        };
        *staging = Some((tex, alloc_w, rh));
    }

    let Some((ref staging_tex, _, _)) = *staging else {
        return false;
    };

    let out_w = output_rect.width.max(1);
    let out_h = output_rect.height.max(1);
    let rel_left = (copy_rect.x - output_rect.x).clamp(0, out_w - 1);
    let rel_top = (copy_rect.y - output_rect.y).clamp(0, out_h - 1);
    let rel_right = (copy_rect.right() - output_rect.x).clamp(rel_left + 1, out_w);
    let rel_bottom = (copy_rect.bottom() - output_rect.y).clamp(rel_top + 1, out_h);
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

    // SAFETY: GPU copy & Map run completely OUTSIDE the mutex so UI thread is never blocked!
    unsafe {
        context.CopySubresourceRegion(
            staging_tex,
            0,
            0,
            0,
            0,
            desktop_tex,
            0,
            Some(&src_box),
        );
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: Maps staging texture for CPU readback, always unmapped below.
    if unsafe { context.Map(staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.is_err() {
        return false;
    }

    let row_pitch = mapped.RowPitch as usize;
    let src_ptr = mapped.pData.cast::<u8>();
    let x_off = (copy_rect.x - strip_rect.x).max(0) as usize;
    let cols = (copy_w as usize).min(rw as usize).min(sw.saturating_sub(x_off));
    let rows = (copy_h as usize).min(rh as usize).min(sh);

    // Acquire mutex ONLY for the straight row-by-row diff + `memcpy` (~0.005 ms)!
    // Comparing `dst_row != src_u32` prevents self-triggering DWM feedback loops when only our own
    // `WDA_EXCLUDEFROMCAPTURE` Dock window repaints over a static desktop (e.g. during hover).
    let copied = if let Ok(mut st) = inner.lock()
        && st.strip_rect == strip_rect
        && st.strip_pixels.len() >= sw * sh
    {
        let mut changed = !st.has_live_strip;
        let aligned_u32 = (src_ptr as usize).is_multiple_of(4) && row_pitch.is_multiple_of(4);
        for y in 0..rows {
            let dst_row = &mut st.strip_pixels[y * sw + x_off..y * sw + x_off + cols];
            if aligned_u32 {
                // SAFETY: `src_ptr + y * row_pitch` is 4-byte aligned and covers `cols` BGRA `u32`s.
                let src_u32 = unsafe {
                    std::slice::from_raw_parts(src_ptr.add(y * row_pitch).cast::<u32>(), cols)
                };
                if dst_row != src_u32 {
                    dst_row.copy_from_slice(src_u32);
                    changed = true;
                }
            } else {
                // SAFETY: `y < rows <= rh` and `cols * 4 <= row_pitch`.
                let src_row =
                    unsafe { std::slice::from_raw_parts(src_ptr.add(y * row_pitch), cols * 4) };
                for (dst_px, chunk) in dst_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
                    let px =
                        ((chunk[2] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[0] as u32);
                    if *dst_px != px {
                        *dst_px = px;
                        changed = true;
                    }
                }
            }
        }
        if changed && rows < sh && rows > 0 && cols > 0 {
            let last_start = (rows - 1) * sw + x_off;
            for y in rows..sh {
                st.strip_pixels
                    .copy_within(last_start..last_start + cols, y * sw + x_off);
            }
        }
        st.has_live_strip = true;
        changed
    } else {
        false
    };

    // SAFETY: Pairs with the successful `Map` call above.
    unsafe {
        context.Unmap(staging_tex, 0);
    }
    copied
}

fn frame_intersects_rect(
    duplication: &IDXGIOutputDuplication,
    dirty_buf: &mut Vec<RECT>,
    move_buf: &mut Vec<DXGI_OUTDUPL_MOVE_RECT>,
    output_rect: ScreenRect,
    metadata_bytes: u32,
    target_rect: ScreenRect,
) -> bool {
    if metadata_bytes == 0 {
        return true;
    }

    let rel_l = target_rect.x - output_rect.x;
    let rel_t = target_rect.y - output_rect.y;
    let rel_r = target_rect.right() - output_rect.x;
    let rel_b = target_rect.bottom() - output_rect.y;

    // 1. Check DWM Move Rects (critical for smooth 120 Hz window dragging & page scrolling!).
    let move_size = std::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>();
    let move_cap = (metadata_bytes as usize / move_size).max(1);
    if move_buf.len() < move_cap {
        move_buf.resize(move_cap, DXGI_OUTDUPL_MOVE_RECT::default());
    }
    let mut move_req: u32 = 0;
    // SAFETY: Buffer size in bytes matches `move_buf`.
    if unsafe {
        duplication.GetFrameMoveRects(
            (move_buf.len() * move_size) as u32,
            move_buf.as_mut_ptr(),
            &mut move_req,
        )
    }
    .is_ok()
    {
        let move_count = (move_req as usize) / move_size;
        for m in &move_buf[..move_count] {
            let r = m.DestinationRect;
            if r.left < rel_r && r.right > rel_l && r.top < rel_b && r.bottom > rel_t {
                return true;
            }
        }
    }

    // 2. Check DWM Dirty Rects (video playback, cursor/window repaints, animations).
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
    if count == 0 && move_req == 0 {
        return true;
    }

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
                move_buf: Vec::with_capacity(8),
                has_initial_frame: false,
            });
        }
    }
    None
}

fn is_popup_menu_overlapping(target_rect: ScreenRect) -> bool {
    for cls in [w!("#32768"), w!("Xaml_WindowedPopupClass")] {
        // SAFETY: Fast read-only `FindWindowW` + visibility/rect check.
        if let Ok(hwnd) = unsafe { FindWindowW(cls, PCWSTR::null()) }
            && !hwnd.is_invalid()
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            let mut rc = RECT::default();
            // SAFETY: Valid `RECT` pointer.
            if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok()
                && rc.left < target_rect.right()
                && rc.right > target_rect.x
                && rc.top < target_rect.bottom()
                && rc.bottom > target_rect.y
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_capture_stays_transparent_and_live_black_is_opaque() {
        let backdrop = DxgiLiveBackdrop::new();
        let rect = ScreenRect::new(0, 0, 2, 1);
        let mut pixels = [0x00_336699; 2];
        assert!(backdrop.consume_frame_rect(rect, &mut pixels));
        assert_eq!(pixels, [0, 0]);

        {
            let mut state = backdrop.shared.inner.lock().unwrap();
            state.strip_rect = rect;
            state.strip_pixels = vec![0, 0x00_336699];
            state.has_live_strip = true;
        }
        assert!(backdrop.consume_frame_rect(rect, &mut pixels));
        assert_eq!(pixels, [0xFF_000000, 0xFF_336699]);
    }
}
