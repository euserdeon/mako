use std::cell::RefCell;
use std::ffi::c_void;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAS_STILL_DRAWING, DXGI_FRAME_STATISTICS, DXGI_PRESENT, DXGI_PRESENT_DO_NOT_WAIT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;

use crate::gpu::Gpu;

/// What one thread shows its surfaces with: the graphics device all of them share (`Gpu`), and a
/// composition of its own. Reused across the Dock and its menus, so opening popups incurs zero
/// device-creation latency (~0.4 ms swapchain bind).
pub struct DCompContext {
    gpu: Gpu,
    factory: IDXGIFactory2,
    dcomp: IDCompositionDevice,
}

/// The same with a device nobody else draws with, for whoever waits for what the GPU makes.
pub(crate) struct DCompAlone(DCompContext);

impl std::ops::Deref for DCompAlone {
    type Target = DCompContext;

    fn deref(&self) -> &DCompContext {
        &self.0
    }
}

impl DCompAlone {
    pub(crate) fn new() -> Option<Self> {
        DCompContext::with(Gpu::alone(None)?).map(Self)
    }

    pub(crate) fn immediate_context(&self) -> &ID3D11DeviceContext {
        self.0.gpu.context_alone()
    }
}

impl DCompContext {
    pub(crate) fn dxgi_device(&self) -> windows::core::Result<IDXGIDevice> {
        self.device().cast()
    }

    pub fn new() -> Option<Self> {
        Self::with(Gpu::shared(None)?)
    }

    pub(crate) fn for_dock(rect: ScreenRect) -> Option<Self> {
        crate::dock_capture::adapter_for_rect(rect)
            .and_then(|adapter| Self::with(Gpu::shared(Some(&adapter))?))
            .or_else(Self::new)
    }

    pub(crate) fn device(&self) -> &ID3D11Device {
        self.gpu.device()
    }

    /// The composition device, for a surface of one's own.
    pub(crate) fn composition(&self) -> &IDCompositionDevice {
        &self.dcomp
    }

    pub(crate) fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// A device of one's own, with its context.
    #[cfg(test)]
    pub(crate) fn create_hardware(
        adapter: Option<&IDXGIAdapter>,
    ) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let gpu = Gpu::alone(adapter)?;
        Some((gpu.device().clone(), gpu.context_alone().clone()))
    }

    fn with(gpu: Gpu) -> Option<Self> {
        let dxgi_device: IDXGIDevice = gpu.device().cast().ok()?;
        let adapter: IDXGIAdapter = gpu.adapter().ok()?;
        // SAFETY: Queries the DXGI factory for `CreateSwapChainForComposition`.
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent() }.ok()?;
        // SAFETY: Creates DirectComposition device bound to our DXGI device.
        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi_device) }.ok()?;
        Some(Self { gpu, factory, dcomp })
    }

    /// Creates a native GPU Flip-Model transparent per-pixel-alpha DirectComposition surface
    /// bound to `hwnd` (`WS_EX_NOREDIRECTIONBITMAP`) for true 120/144/240 Hz DWM composition.
    pub fn create_surface(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
        waitable_latency: bool,
    ) -> Option<DCompWindowSurface> {
        let w = width.max(1);
        let h = height.max(1);
        let flags = if waitable_latency {
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
        } else {
            0
        };
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: flags,
        };

        // SAFETY: Creates a premultiplied-alpha flip-model swapchain for DirectComposition.
        let swap_chain = unsafe {
            self.factory
                .CreateSwapChainForComposition(self.device(), &desc, None)
        }
        .ok()?;

        let waitable_chain = if waitable_latency {
            let chain = swap_chain.cast::<IDXGISwapChain2>().ok()?;
            // SAFETY: Latency = 1 locks every visible `Present(1, 0)` 1:1 to hardware VSync
            // with minimum latency and zero 2-frame startup burst.
            unsafe { chain.SetMaximumFrameLatency(1) }.ok()?;
            Some(chain)
        } else {
            None
        };

        // SAFETY: Binds swapchain -> visual -> HWND DirectComposition target and commits once.
        let target = unsafe { self.dcomp.CreateTargetForHwnd(hwnd, true) }.ok()?;
        let visual = unsafe { self.dcomp.CreateVisual() }.ok()?;
        unsafe {
            visual.SetContent(&swap_chain).ok()?;
            target.SetRoot(&visual).ok()?;
            self.dcomp.Commit().ok()?;
        }

        let waitable_handle = if let Some(chain) = waitable_chain {
            // SAFETY: The configured swap chain owns the latency event until it returns this handle.
            let handle = unsafe { chain.GetFrameLatencyWaitableObject() };
            if handle.is_invalid() {
                return None;
            }
            Some(handle)
        } else {
            None
        };

        Some(DCompWindowSurface {
            gpu: self.gpu.clone(),
            dcomp: self.dcomp.clone(),
            swap_chain,
            _target: target,
            _visual: visual,
            waitable_handle,
            turns: None,
            width: w,
            height: h,
            flags,
        })
    }
}

/// Whose turn it is on a swap chain that is to have one frame on its way at a time. Its event comes
/// once for each frame it takes, those handed over without waiting for it too (the one a window
/// opens with, or one after a stall). Counted as turns, theirs would keep one more frame waiting in
/// line from then on, each time that happens, and what is on the screen that much later.
pub(crate) struct FrameTurns {
    /// The next frame has its turn.
    ready: bool,
    /// Frames handed over before their turn whose event has yet to come.
    early: u32,
    /// The last event was that of the last early one: if none follows, it was not early after all.
    settled: bool,
}

/// A new chain takes a frame at once, whether or not its first event was waited for already.
impl Default for FrameTurns {
    fn default() -> Self {
        Self { ready: true, early: 0, settled: false }
    }
}

impl FrameTurns {
    /// The chain's event came. Whether the next frame may be drawn.
    fn came(&mut self) -> bool {
        self.settled = self.early == 1;
        if self.early > 0 {
            self.early -= 1;
        } else {
            self.ready = true;
        }
        self.ready
    }

    /// A frame is handed over.
    fn handed(&mut self) {
        if !std::mem::take(&mut self.ready) && !std::mem::take(&mut self.settled) {
            self.early += 1;
        }
    }
}

/// Per-window DirectComposition Flip-Model surface (`DXGI_FORMAT_B8G8R8A8_UNORM` premultiplied).
pub struct DCompWindowSurface {
    gpu: Gpu,
    dcomp: IDCompositionDevice,
    swap_chain: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    waitable_handle: Option<HANDLE>,
    /// `count_turns`.
    turns: Option<RefCell<FrameTurns>>,
    width: u32,
    height: u32,
    flags: u32,
}

impl DCompWindowSurface {
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn backbuffer(&self) -> windows::core::Result<ID3D11Texture2D> {
        // SAFETY: The caller holds this reference only until resizing or dropping the chain.
        unsafe { self.swap_chain.GetBuffer(0) }
    }

    /// From now on it keeps count of the turns its event gives (`FrameTurns`). Whoever waits for
    /// that event itself says so (`turn_came`).
    pub(crate) fn count_turns(&mut self) {
        self.turns = Some(RefCell::default());
    }

    /// Its event was waited for, and came. Whether a frame may be drawn now.
    pub(crate) fn turn_came(&self) -> bool {
        self.turns.as_ref().is_none_or(|turns| turns.borrow_mut().came())
    }

    /// Whether a frame may be drawn now, without waiting for it.
    pub(crate) fn take_turn(&self) -> bool {
        let Some(handle) = self.waitable_handle else {
            return true;
        };
        // SAFETY: The live swap chain's own event, looked at without waiting.
        let came = || unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
        let Some(turns) = &self.turns else {
            return came();
        };
        let mut turns = turns.borrow_mut();
        while came() {
            turns.came();
        }
        turns.ready
    }

    /// A frame is about to be handed over, in its turn or not.
    fn hand_over(&self) {
        if let Some(turns) = &self.turns {
            self.take_turn();
            turns.borrow_mut().handed();
        }
    }

    pub(crate) fn present_gpu(&self) -> windows::core::Result<()> {
        self.hand_over();
        // SAFETY: The window thread submits the render and the flip on the same device.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)).ok() }
    }

    /// As `present_gpu`, but never waits for the graphics card: `false`, with nothing shown, while
    /// that has yet to draw what it was given before.
    pub(crate) fn present_gpu_unless_busy(&self) -> windows::core::Result<bool> {
        // SAFETY: As in `present_gpu`.
        let shown = unsafe { self.swap_chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        if shown == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(false);
        }
        shown.ok().map(|()| true)
    }

    /// The last present that reached the screen, and the refresh it did at: for the frame log.
    pub(crate) fn last_shown(&self) -> Option<(u32, u32)> {
        let mut stats = DXGI_FRAME_STATISTICS::default();
        // SAFETY: A read-only query into a local.
        unsafe { self.swap_chain.GetFrameStatistics(&mut stats) }.ok()?;
        Some((stats.PresentCount, stats.PresentRefreshCount))
    }

    pub(crate) fn present_gpu_vsync(&self) -> windows::core::Result<()> {
        self.hand_over();
        // SAFETY: Queues a VSync-aligned flip on this DirectComposition swap chain so
        // `waitable_handle()` wakes on exact monitor hardware VSync (120/144/240 Hz).
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)).ok() }
    }

    /// Returns the hardware VSync frame-latency waitable `HANDLE` if created with `waitable_latency = true`.
    #[inline]
    pub fn waitable_handle(&self) -> Option<HANDLE> {
        self.waitable_handle
    }

    /// Resizes the swapchain backbuffers if dimensions changed, and commits DirectComposition.
    pub fn resize_if_needed(&mut self, width: u32, height: u32) -> bool {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h {
            return true;
        }
        // SAFETY: No outstanding backbuffer refs exist between presents.
        let ok = unsafe {
            self.swap_chain
                .ResizeBuffers(0, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(self.flags as i32))
        }
        .is_ok();
        if ok {
            self.width = w;
            self.height = h;
            // SAFETY: Commits updated surface dimensions to DWM.
            let _ = unsafe { self.dcomp.Commit() };
        }
        ok
    }

    /// Uploads a premultiplied `0xAARRGGBB` (`BGRA` little-endian) CPU framebuffer directly to the
    /// GPU swapchain backbuffer (`~0.04 ms`) and presents it to DWM (`sync_interval`: `1` = VSync, `0` = immediate).
    pub fn present_premul_bgra(&mut self, pixels: &[u32], width: u32, height: u32, sync_interval: u32) -> bool {
        let w = width.max(1);
        let h = height.max(1);
        let needed = (w as usize).saturating_mul(h as usize);
        if pixels.len() < needed || !self.resize_if_needed(w, h) {
            return false;
        }
        // SAFETY: Borrows backbuffer 0 transiently, uploads premul BGRA bytes, then drops ref before Present.
        let Ok(back_buf) = (unsafe { self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) }) else {
            return false;
        };
        let turn = self.gpu.turn();
        unsafe {
            turn.UpdateSubresource(
                &back_buf,
                0,
                None,
                pixels.as_ptr().cast::<c_void>(),
                w * 4,
                0,
            );
        }
        drop(back_buf);
        // SAFETY: Flips backbuffer directly into DWM DirectComposition tree (true 120/144/240 Hz!).
        unsafe { self.swap_chain.Present(sync_interval, DXGI_PRESENT(0)) }.is_ok()
    }
}

impl Drop for DCompWindowSurface {
    fn drop(&mut self) {
        // SAFETY: Disconnect the swapchain from the DWM visual tree and commit so DWM releases its
        // server-side references immediately instead of retaining them until the next commit.
        unsafe {
            let _ = self._visual.SetContent(None);
            let _ = self._target.SetRoot(None);
            let _ = self.dcomp.Commit();
        }
        if let Some(h) = self.waitable_handle.take()
            && !h.is_invalid()
        {
            // SAFETY: Closes waitable handle returned by `GetFrameLatencyWaitableObject`.
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FrameTurns;

    /// A swap chain and whoever draws on it, refresh by refresh.
    #[derive(Default)]
    struct Drawn {
        turns: FrameTurns,
        /// Frames on their way to the screen, and events nobody has looked at.
        waiting: u32,
        events: u32,
    }

    impl Drawn {
        fn hand_over(&mut self) {
            // As `DCompWindowSurface::take_turn`.
            for _ in 0..std::mem::take(&mut self.events) {
                self.turns.came();
            }
            self.turns.handed();
            self.waiting += 1;
        }

        /// The chain takes a frame, and one is drawn if that makes it its turn.
        fn refresh(&mut self) -> bool {
            if self.waiting > 0 {
                self.waiting -= 1;
                self.events += 1;
            }
            let due = self.events > 0 && {
                self.events -= 1;
                self.turns.came()
            };
            if due {
                self.hand_over();
            }
            due
        }
    }

    #[test]
    fn a_frame_goes_out_at_every_refresh_from_the_first() {
        // Its first event, waited for by whoever made the window or not.
        for events in [0, 1] {
            let mut drawn = Drawn { events, ..Drawn::default() };
            drawn.hand_over();
            assert!((0..100).all(|_| drawn.refresh()), "{events}");
            assert_eq!((drawn.waiting, drawn.events), (1, 0));
        }
    }

    #[test]
    fn frames_out_of_turn_leave_no_line_behind_them_however_often() {
        let mut drawn = Drawn { events: 1, ..Drawn::default() };
        for _ in 0..40 {
            // As it opens, and after a stall.
            drawn.hand_over();
            drawn.hand_over();
            for _ in 0..4 {
                drawn.refresh();
            }
            for _ in 0..20 {
                assert!(drawn.refresh());
                assert_eq!((drawn.waiting, drawn.events), (1, 0));
            }
        }
    }

    #[test]
    fn an_event_that_never_came_does_not_hold_the_frames_up_again_and_again() {
        let mut drawn = Drawn::default();
        drawn.hand_over();
        assert!((0..10).all(|_| drawn.refresh()));
        // Lost: none is on its way, and nothing is to come until one goes out for lack of it.
        drawn.waiting = 0;
        let mut stalls = 0;
        for _ in 0..100 {
            if !drawn.refresh() && drawn.waiting == 0 {
                stalls += 1;
                drawn.hand_over();
            }
        }
        assert!(stalls <= 2, "{stalls}");
    }
}
