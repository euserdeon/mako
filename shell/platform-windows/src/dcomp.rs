use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::{Rc, Weak};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIDevice1, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::core::Interface;

/// Shared single-thread D3D11 + DirectComposition GPU context reused across the Dock and Context Menu
/// so opening popups incurs zero device-creation latency (~0.4 ms swapchain bind).
pub struct DCompContext {
    context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    dcomp: IDCompositionDevice,
    _device: ID3D11Device,
}

impl DCompContext {
    pub(crate) fn dxgi_device(&self) -> windows::core::Result<IDXGIDevice> {
        self._device.cast()
    }

    pub fn new() -> Option<Self> {
        Self::on_adapter(None)
    }

    /// The one the Docks are drawn with, on the adapter `rect` is shown by. All of them are drawn
    /// on one thread, and share it: a device of their own costs each 16 threads of the driver's,
    /// 570 handles and 17 MB.
    pub(crate) fn for_dock(rect: ScreenRect) -> Option<Rc<Self>> {
        thread_local! {
            static SHARED: RefCell<Vec<Weak<DCompContext>>> = const { RefCell::new(Vec::new()) };
        }
        let adapter = crate::dock_capture::adapter_for_rect(rect);
        let wanted = adapter.as_ref().and_then(adapter_id);
        SHARED.with_borrow_mut(|shared| {
            shared.retain(|one| one.strong_count() > 0);
            let there = shared
                .iter()
                .filter_map(Weak::upgrade)
                .find(|one| wanted.is_some() && one.adapter_id() == wanted && one.works());
            there.or_else(|| {
                let made = adapter
                    .and_then(|adapter| Self::on_adapter(Some(&adapter)))
                    .or_else(Self::new)
                    .map(Rc::new)?;
                shared.push(Rc::downgrade(&made));
                Some(made)
            })
        })
    }

    fn adapter_id(&self) -> Option<(u32, i32)> {
        // SAFETY: Plain query of a live device.
        adapter_id(&unsafe { self.dxgi_device().ok()?.GetAdapter() }.ok()?)
    }

    /// Whether the driver still has it: one that was reset or updated takes its devices along.
    fn works(&self) -> bool {
        // SAFETY: Plain query of a live device.
        unsafe { self._device.GetDeviceRemovedReason() }.is_ok()
    }

    pub(crate) fn device(&self) -> &ID3D11Device {
        &self._device
    }

    /// The composition device, for a surface of one's own.
    pub(crate) fn composition(&self) -> &IDCompositionDevice {
        &self.dcomp
    }

    pub(crate) fn immediate_context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub(crate) fn create_hardware(
        adapter: Option<&IDXGIAdapter>,
    ) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;

        // SAFETY: Creates a hardware BGRA-capable D3D11 device owned by this struct.
        unsafe {
            D3D11CreateDevice(
                adapter,
                if adapter.is_some() {
                    D3D_DRIVER_TYPE_UNKNOWN
                } else {
                    D3D_DRIVER_TYPE_HARDWARE
                },
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
        }
        Some((device?, context?))
    }

    fn on_adapter(adapter: Option<&IDXGIAdapter>) -> Option<Self> {
        let (device, context) = Self::create_hardware(adapter)?;
        let dxgi_device: IDXGIDevice = device.cast().ok()?;
        if let Ok(dxgi_dev1) = device.cast::<IDXGIDevice1>() {
            // SAFETY: Keep frame queue depth at 1 for minimal input-to-photon latency.
            let _ = unsafe { dxgi_dev1.SetMaximumFrameLatency(1) };
        }
        // SAFETY: Queries parent adapter & DXGI factory for `CreateSwapChainForComposition`.
        let adapter = unsafe { dxgi_device.GetAdapter() }.ok()?;
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent() }.ok()?;
        // SAFETY: Creates DirectComposition device bound to our DXGI device.
        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi_device) }.ok()?;

        Some(Self {
            context,
            factory,
            dcomp,
            _device: device,
        })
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
                .CreateSwapChainForComposition(&self._device, &desc, None)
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
            context: self.context.clone(),
            dcomp: self.dcomp.clone(),
            swap_chain,
            _target: target,
            _visual: visual,
            waitable_handle,
            width: w,
            height: h,
            flags,
        })
    }
}

/// Which adapter it is, for as long as Windows runs.
fn adapter_id(adapter: &IDXGIAdapter) -> Option<(u32, i32)> {
    // SAFETY: Reads the description of a live adapter.
    let about = unsafe { adapter.GetDesc() }.ok()?;
    Some((about.AdapterLuid.LowPart, about.AdapterLuid.HighPart))
}

/// Per-window DirectComposition Flip-Model surface (`DXGI_FORMAT_B8G8R8A8_UNORM` premultiplied).
pub struct DCompWindowSurface {
    context: ID3D11DeviceContext,
    dcomp: IDCompositionDevice,
    swap_chain: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    waitable_handle: Option<HANDLE>,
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

    pub(crate) fn present_gpu(&self) -> windows::core::Result<()> {
        // SAFETY: The window thread submits the render and the flip on the same device.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)).ok() }
    }

    pub(crate) fn present_gpu_vsync(&self) -> windows::core::Result<()> {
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
        unsafe {
            self.context.UpdateSubresource(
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
    use super::*;

    #[test]
    fn the_docks_of_one_adapter_share_a_device_for_as_long_as_one_is_there() {
        let place = ScreenRect::new(0, 0, 64, 64);
        let Some(first) = DCompContext::for_dock(place) else {
            return;
        };
        let second = DCompContext::for_dock(place).expect("as the first");
        assert!(Rc::ptr_eq(&first, &second));
        let gone = Rc::downgrade(&first);
        drop((first, second));
        assert!(gone.upgrade().is_none(), "nothing else holds it");
        assert!(DCompContext::for_dock(place).is_some(), "and the next one gets another");
    }
}
