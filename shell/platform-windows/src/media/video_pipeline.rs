//! D3D11 flip-model video presenter supporting zero-copy D3D11VA surfaces and software planes.
//!
//! Renders NV12, P010, planar 8/10-bit YUV, and BGRA8 video frames via `video_present.hlsl` into
//! a DXGI `FLIP_DISCARD` composition swapchain hosted below Mako's UI overlay (`SwapChainLayer`).

use std::ffi::c_void;
use std::mem::size_of;

use media_core::{AspectRatioMode, ColorDescriptor, PixelFormat, VideoSink, VideoViewport};
use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, HANDLE};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_SAMPLER_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12,
    DXGI_FORMAT_P010, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R16_UNORM,
    DXGI_FORMAT_R16G16_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISwapChain1, IDXGISwapChain2,
};
use windows::core::{Error, Interface, Result};

use crate::app_window::MakoAppWindow;
use crate::comp_backdrop::SwapChainLayer;
use crate::dock_glass::blob_bytes;
use crate::gpu::Gpu;
use crate::media::shader::{
    VideoShaderParams, compile_video_pixel_shader, compile_video_vertex_shader,
};

/// Decoded video frame submitted to [`VideoPresenter::present_frame`].
pub enum VideoFrameSurface<'a> {
    /// Zero-copy hardware surface decoded on the presenter's D3D11 device (`NV12` or `P010`).
    ///
    /// When `texture` is a multi-slice D3D11VA decode pool (`ArraySize > 1`), the active
    /// `array_slice` is copied GPU-to-GPU into a single-slice staging texture so the decoder can
    /// immediately recycle its DPB slot and paused frames stay valid across window resizes.
    HardwareTexture {
        texture: &'a ID3D11Texture2D,
        array_slice: u32,
        width: u32,
        height: u32,
        format: PixelFormat,
    },
    /// CPU-decoded planar/semi-planar/BGRA frame uploaded directly to persistent GPU plane textures.
    SoftwarePlanes {
        plane0: &'a [u8],
        stride0: u32,
        plane1: Option<&'a [u8]>,
        stride1: u32,
        plane2: Option<&'a [u8]>,
        stride2: u32,
        width: u32,
        height: u32,
        format: PixelFormat,
    },
}

/// RAII guard for a DXGI waitable frame-latency `HANDLE`.
struct WaitableHandle(HANDLE);

impl Drop for WaitableHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle returned by `GetFrameLatencyWaitableObject` is owned by this guard.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Cached GPU texture + SRV pair for software plane uploads.
struct PlaneTexture {
    texture: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
}

/// Bytes of one point of a plane, in the formats that planes are uploaded in.
fn bytes_per_pixel(format: DXGI_FORMAT) -> u32 {
    match format {
        DXGI_FORMAT_R8_UNORM => 1,
        DXGI_FORMAT_R16G16_UNORM => 4,
        _ => 2,
    }
}

/// Parameters describing one CPU-backed plane to upload to the GPU.
struct PlaneUploadSpec<'a> {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    bytes: &'a [u8],
    stride: u32,
}

/// Persistent single-slice GPU copy target for multi-slice D3D11VA texture arrays.
struct HardwareScratch {
    texture: ID3D11Texture2D,
    y_srv: ID3D11ShaderResourceView,
    uv_srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    dxgi_format: DXGI_FORMAT,
}

/// GPU resource backing the most recently presented frame so window resizes or aspect-ratio
/// changes can redraw the paused video directly from VRAM without keeping a CPU copy.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LastFrameSource {
    HardwareScratch,
    SoftwarePlanes,
}

#[derive(Clone, Copy)]
struct LastPresentedFrame {
    source: LastFrameSource,
    format: PixelFormat,
    tex_width: u32,
    tex_height: u32,
}

/// Direct3D 11 video presenter backed by a DXGI flip-model composition swapchain.
pub struct VideoPresenter {
    // Drop the compositor visual layer before tearing down the swapchain and D3D11 device.
    layer: Option<SwapChainLayer>,
    rtv: Option<ID3D11RenderTargetView>,
    hw_scratch: Option<HardwareScratch>,
    sw_planes: [Option<PlaneTexture>; 3],
    last_frame: Option<LastPresentedFrame>,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    constant_buffer: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    waitable: Option<WaitableHandle>,
    swap_chain: IDXGISwapChain1,
    gpu: Gpu,
    swap_flags: u32,
    output_width: u32,
    output_height: u32,
    video_width: u32,
    video_height: u32,
    sar_num: u32,
    sar_den: u32,
    color: ColorDescriptor,
    aspect_mode: AspectRatioMode,
}

impl VideoPresenter {
    /// Creates a new D3D11 video presenter using a dedicated video-capable device (`Gpu::alone_video`)
    /// with automatic fallback to `Gpu::alone` if hardware video support is unavailable.
    pub fn new(width: u32, height: u32, waitable_latency: bool) -> Result<Self> {
        let gpu = Gpu::alone_video(None)
            .or_else(|| Gpu::alone(None))
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        Self::with_gpu(gpu, width, height, waitable_latency)
    }

    fn with_gpu(gpu: Gpu, width: u32, height: u32, waitable_latency: bool) -> Result<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let adapter = gpu.adapter()?;
        // SAFETY: Queries the parent DXGI factory of the live hardware adapter.
        let factory: IDXGIFactory2 = unsafe { adapter.GetParent() }?;

        let swap_flags = if waitable_latency {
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
            Flags: swap_flags,
        };
        // SAFETY: Creates a flip-model composition swapchain bound to our dedicated D3D11 device.
        let swap_chain =
            unsafe { factory.CreateSwapChainForComposition(gpu.device(), &desc, None) }?;

        let waitable = if waitable_latency {
            let chain2: IDXGISwapChain2 = swap_chain.cast()?;
            // SAFETY: Latency = 1 keeps presentation locked 1:1 to display VSync.
            unsafe { chain2.SetMaximumFrameLatency(1) }?;
            // SAFETY: Owned by `WaitableHandle` and closed on drop.
            let handle = unsafe { chain2.GetFrameLatencyWaitableObject() };
            if handle.is_invalid() {
                None
            } else {
                Some(WaitableHandle(handle))
            }
        } else {
            None
        };

        let vs_blob = compile_video_vertex_shader()?;
        let ps_blob = compile_video_pixel_shader()?;
        let mut vertex_shader = None;
        let mut pixel_shader = None;
        // SAFETY: Compiled DXBC blobs stay alive for the duration of shader creation.
        unsafe {
            gpu.device().CreateVertexShader(
                blob_bytes(&vs_blob),
                None,
                Some(&mut vertex_shader),
            )?;
            gpu.device()
                .CreatePixelShader(blob_bytes(&ps_blob), None, Some(&mut pixel_shader))?;
        }
        let vertex_shader = vertex_shader.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let pixel_shader = pixel_shader.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;

        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<VideoShaderParams>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let mut constant_buffer = None;
        // SAFETY: Creates a 16-byte-aligned constant buffer for `VideoShaderParams`.
        unsafe {
            gpu.device()
                .CreateBuffer(&cb_desc, None, Some(&mut constant_buffer))?;
        }
        let constant_buffer = constant_buffer.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        // SAFETY: Creates a linear clamp sampler owned by this presenter.
        unsafe {
            gpu.device()
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
        }
        let sampler = sampler.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;

        let rtv = create_backbuffer_rtv(gpu.device(), &swap_chain)?;

        Ok(Self {
            layer: None,
            rtv: Some(rtv),
            hw_scratch: None,
            sw_planes: [None, None, None],
            last_frame: None,
            vertex_shader,
            pixel_shader,
            constant_buffer,
            sampler,
            waitable,
            swap_chain,
            gpu,
            swap_flags,
            output_width: w,
            output_height: h,
            video_width: 0,
            video_height: 0,
            sar_num: 1,
            sar_den: 1,
            color: ColorDescriptor::sdr_bt709(),
            aspect_mode: AspectRatioMode::Auto,
        })
    }

    /// Returns the dedicated D3D11 device so hardware decoders (`D3D11VA`) can share it zero-copy.
    pub fn device(&self) -> &ID3D11Device {
        self.gpu.device()
    }

    /// Whether the underlying D3D11 device was created with `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`.
    pub fn supports_hardware_video(&self) -> bool {
        self.gpu.supports_video()
    }

    /// Returns the DXGI composition swapchain.
    pub fn swap_chain(&self) -> &IDXGISwapChain1 {
        &self.swap_chain
    }

    /// Returns the DXGI frame-latency waitable `HANDLE`, if enabled.
    pub fn waitable_handle(&self) -> Option<HANDLE> {
        self.waitable.as_ref().map(|h| h.0)
    }

    /// Current swapchain output size in physical pixels.
    pub const fn output_size(&self) -> (u32, u32) {
        (self.output_width, self.output_height)
    }

    /// Attaches this presenter's swapchain below `window`'s drawn UI overlay.
    pub fn attach_to_window(&mut self, window: &MakoAppWindow) -> bool {
        self.layer = window.add_swapchain_layer(&self.swap_chain);
        self.layer.is_some()
    }

    /// Updates the compositor visual's position and size in physical window coordinates.
    pub fn set_layer_bounds(&self, x: f32, y: f32, width: f32, height: f32) -> Result<()> {
        if let Some(layer) = &self.layer {
            layer.set_bounds(x, y, width, height)?;
        }
        Ok(())
    }

    /// Shows or hides the compositor video visual without tearing down the swapchain.
    pub fn set_layer_visible(&self, visible: bool) -> Result<()> {
        if let Some(layer) = &self.layer {
            layer.set_visible(visible)?;
        }
        Ok(())
    }

    /// Detaches the compositor visual from its host window.
    pub fn detach_from_window(&mut self) {
        self.layer = None;
    }

    /// Updates sample aspect ratio for anamorphic video streams.
    pub fn set_sample_aspect_ratio(&mut self, sar_num: u32, sar_den: u32) {
        self.sar_num = sar_num.max(1);
        self.sar_den = sar_den.max(1);
    }

    /// Computes the active letterboxed/pillarboxed/cropped video viewport inside the swapchain.
    pub fn active_viewport(&self) -> VideoViewport {
        self.aspect_mode.compute_viewport(
            self.output_width as f32,
            self.output_height as f32,
            self.video_width,
            self.video_height,
            self.sar_num,
            self.sar_den,
        )
    }

    /// Resizes the DXGI swapchain backbuffers cleanly, recreating the cached render target view.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let w = width.max(1);
        let h = height.max(1);
        if self.output_width == w && self.output_height == h {
            return Ok(());
        }
        // Release all backbuffer references before `ResizeBuffers`.
        self.rtv = None;
        {
            let turn = self.gpu.turn();
            // SAFETY: Unbinds any stale RTV before resizing the swapchain.
            unsafe { turn.OMSetRenderTargets(None, None) };
        }
        // SAFETY: Zero backbuffer references remain alive across `ResizeBuffers`.
        unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(self.swap_flags as i32),
            )?;
        }
        self.output_width = w;
        self.output_height = h;
        self.rtv = Some(create_backbuffer_rtv(self.gpu.device(), &self.swap_chain)?);
        Ok(())
    }

    /// Renders a hardware or software video frame into the swapchain and presents it.
    pub fn present_frame(
        &mut self,
        surface: &VideoFrameSurface<'_>,
        color: ColorDescriptor,
        sync_interval: u32,
    ) -> Result<()> {
        let (video_w, video_h, format, tex_w, tex_h, srvs, last_source) = match surface {
            VideoFrameSurface::HardwareTexture {
                texture,
                array_slice,
                width,
                height,
                format,
            } => {
                let (tw, th, y_srv, uv_srv, in_scratch) =
                    self.prepare_hardware_srvs(texture, *array_slice, *format)?;
                (
                    *width,
                    *height,
                    *format,
                    tw,
                    th,
                    [Some(y_srv), Some(uv_srv), None],
                    in_scratch.then_some(LastFrameSource::HardwareScratch),
                )
            }
            VideoFrameSurface::SoftwarePlanes {
                plane0,
                stride0,
                plane1,
                stride1,
                plane2,
                stride2,
                width,
                height,
                format,
            } => {
                self.upload_software_planes(
                    *format, *width, *height, plane0, *stride0, *plane1, *stride1, *plane2,
                    *stride2,
                )?;
                let srvs = [
                    self.sw_planes[0].as_ref().map(|p| p.srv.clone()),
                    self.sw_planes[1].as_ref().map(|p| p.srv.clone()),
                    self.sw_planes[2].as_ref().map(|p| p.srv.clone()),
                ];
                (
                    *width,
                    *height,
                    *format,
                    *width,
                    *height,
                    srvs,
                    Some(LastFrameSource::SoftwarePlanes),
                )
            }
        };

        self.video_width = video_w;
        self.video_height = video_h;
        self.color = color;
        self.last_frame = last_source.map(|source| LastPresentedFrame {
            source,
            format,
            tex_width: tex_w,
            tex_height: tex_h,
        });

        self.draw_srvs_and_present(&srvs, format, tex_w, tex_h, sync_interval)
    }

    /// Re-renders and presents the most recently uploaded frame directly from GPU textures
    /// (`sw_planes` or `hw_scratch`) after a swapchain resize or aspect-ratio change.
    ///
    /// Returns `Ok(true)` if a retained GPU frame was redrawn, or `Ok(false)` when idle/cleared.
    pub fn re_present_last(&self) -> Result<bool> {
        let Some(last) = self.last_frame else {
            return Ok(false);
        };
        if self.video_width == 0 || self.video_height == 0 {
            return Ok(false);
        }
        let srvs = match last.source {
            LastFrameSource::HardwareScratch => {
                let Some(scratch) = &self.hw_scratch else {
                    return Ok(false);
                };
                [
                    Some(scratch.y_srv.clone()),
                    Some(scratch.uv_srv.clone()),
                    None,
                ]
            }
            LastFrameSource::SoftwarePlanes => {
                if self.sw_planes[0].is_none() {
                    return Ok(false);
                }
                [
                    self.sw_planes[0].as_ref().map(|p| p.srv.clone()),
                    self.sw_planes[1].as_ref().map(|p| p.srv.clone()),
                    self.sw_planes[2].as_ref().map(|p| p.srv.clone()),
                ]
            }
        };
        self.draw_srvs_and_present(&srvs, last.format, last.tex_width, last.tex_height, 0)?;
        Ok(true)
    }

    fn draw_srvs_and_present(
        &self,
        srvs: &[Option<ID3D11ShaderResourceView>; 3],
        format: PixelFormat,
        tex_w: u32,
        tex_h: u32,
        sync_interval: u32,
    ) -> Result<()> {
        let params = VideoShaderParams::from_frame(
            format,
            self.color,
            self.video_width,
            self.video_height,
            tex_w,
            tex_h,
        );
        let vp = self.active_viewport();
        let d3d_vp = D3D11_VIEWPORT {
            TopLeftX: vp.x,
            TopLeftY: vp.y,
            Width: vp.width.max(1.0),
            Height: vp.height.max(1.0),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };

        let rtv = self
            .rtv
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        {
            let turn = self.gpu.turn();
            // SAFETY: Single-owner context turn; all resources are live on `self.gpu.device()`.
            unsafe {
                turn.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
                turn.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                turn.RSSetViewports(Some(&[d3d_vp]));
                turn.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                turn.VSSetShader(&self.vertex_shader, None);
                turn.PSSetShader(&self.pixel_shader, None);
                turn.UpdateSubresource(
                    &self.constant_buffer,
                    0,
                    None,
                    (&raw const params).cast::<c_void>(),
                    0,
                    0,
                );
                turn.PSSetConstantBuffers(0, Some(&[Some(self.constant_buffer.clone())]));
                turn.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
                turn.PSSetShaderResources(0, Some(srvs));
                turn.Draw(3, 0);
                // Release SRV bindings immediately so D3D11VA textures are never retained past draw.
                turn.PSSetShaderResources(0, Some(&[None, None, None]));
            }
        }

        // SAFETY: Present outside the context turn so VSync wait never blocks device access.
        unsafe { self.swap_chain.Present(sync_interval, DXGI_PRESENT(0)).ok() }
    }

    /// Clears the swapchain to opaque black and presents once (used when idle/closed).
    pub fn clear_to_black(&mut self) -> Result<()> {
        self.last_frame = None;
        let rtv = self
            .rtv
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        {
            let turn = self.gpu.turn();
            // SAFETY: Clears the live backbuffer RTV to opaque black.
            unsafe {
                turn.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
            }
        }
        // SAFETY: Presents the cleared frame once with sync_interval = 0.
        unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)).ok() }
    }

    fn prepare_hardware_srvs(
        &mut self,
        texture: &ID3D11Texture2D,
        array_slice: u32,
        format: PixelFormat,
    ) -> Result<(
        u32,
        u32,
        ID3D11ShaderResourceView,
        ID3D11ShaderResourceView,
        bool,
    )> {
        let (dxgi_format, y_fmt, uv_fmt) = match format {
            PixelFormat::Nv12 => (
                DXGI_FORMAT_NV12,
                DXGI_FORMAT_R8_UNORM,
                DXGI_FORMAT_R8G8_UNORM,
            ),
            PixelFormat::P010 => (
                DXGI_FORMAT_P010,
                DXGI_FORMAT_R16_UNORM,
                DXGI_FORMAT_R16G16_UNORM,
            ),
            _ => return Err(Error::from_hresult(E_INVALIDARG)),
        };

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Plain metadata query on a live D3D11 texture.
        unsafe { texture.GetDesc(&mut desc) };

        if desc.ArraySize <= 1 && (desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32) != 0 {
            let y_srv = create_2d_srv(self.gpu.device(), texture, y_fmt)?;
            let uv_srv = create_2d_srv(self.gpu.device(), texture, uv_fmt)?;
            return Ok((desc.Width, desc.Height, y_srv, uv_srv, false));
        }

        // Multi-slice D3D11VA decode pool (or non-SRV decoder output): copy the active slice
        // GPU-to-GPU into a reusable single-slice texture.
        let needs_alloc = match &self.hw_scratch {
            Some(s) => {
                s.width != desc.Width || s.height != desc.Height || s.dxgi_format != dxgi_format
            }
            None => true,
        };
        if needs_alloc {
            let scratch_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: dxgi_format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut scratch_tex = None;
            // SAFETY: Allocates a single-slice NV12/P010 texture on the same D3D11 device.
            unsafe {
                self.gpu
                    .device()
                    .CreateTexture2D(&scratch_desc, None, Some(&mut scratch_tex))?;
            }
            let scratch_tex = scratch_tex.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
            let y_srv = create_2d_srv(self.gpu.device(), &scratch_tex, y_fmt)?;
            let uv_srv = create_2d_srv(self.gpu.device(), &scratch_tex, uv_fmt)?;
            self.hw_scratch = Some(HardwareScratch {
                texture: scratch_tex,
                y_srv,
                uv_srv,
                width: desc.Width,
                height: desc.Height,
                dxgi_format,
            });
        }

        let scratch = self
            .hw_scratch
            .as_ref()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let src_subresource = array_slice.min(desc.ArraySize.saturating_sub(1));
        {
            let turn = self.gpu.turn();
            // SAFETY: Pure GPU-to-GPU subresource copy between matching format/size textures.
            unsafe {
                turn.CopySubresourceRegion(
                    &scratch.texture,
                    0,
                    0,
                    0,
                    0,
                    texture,
                    src_subresource,
                    None,
                );
            }
        }
        Ok((
            scratch.width,
            scratch.height,
            scratch.y_srv.clone(),
            scratch.uv_srv.clone(),
            true,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_software_planes(
        &mut self,
        format: PixelFormat,
        width: u32,
        height: u32,
        plane0: &[u8],
        stride0: u32,
        plane1: Option<&[u8]>,
        stride1: u32,
        plane2: Option<&[u8]>,
        stride2: u32,
    ) -> Result<()> {
        let w = width.max(1);
        let h = height.max(1);
        let half_w = w.div_ceil(2);
        let half_h = h.div_ceil(2);

        let plane = |width, height, format, bytes, stride| PlaneUploadSpec {
            width,
            height,
            format,
            bytes,
            stride,
        };
        let specs: [Option<PlaneUploadSpec<'_>>; 3] = match format {
            PixelFormat::Bgra8 => [
                Some(plane(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, plane0, stride0)),
                None,
                None,
            ],
            PixelFormat::Nv12 => [
                Some(plane(w, h, DXGI_FORMAT_R8_UNORM, plane0, stride0)),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R8G8_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                None,
            ],
            PixelFormat::P010 => [
                Some(plane(w, h, DXGI_FORMAT_R16_UNORM, plane0, stride0)),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R16G16_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                None,
            ],
            PixelFormat::Yuv420p => [
                Some(plane(w, h, DXGI_FORMAT_R8_UNORM, plane0, stride0)),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R8_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R8_UNORM,
                    plane2.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride2,
                )),
            ],
            PixelFormat::Yuv420p10 => [
                Some(plane(w, h, DXGI_FORMAT_R16_UNORM, plane0, stride0)),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R16_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                Some(plane(
                    half_w,
                    half_h,
                    DXGI_FORMAT_R16_UNORM,
                    plane2.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride2,
                )),
            ],
            PixelFormat::Yuv422p => [
                Some(plane(w, h, DXGI_FORMAT_R8_UNORM, plane0, stride0)),
                Some(plane(
                    half_w,
                    h,
                    DXGI_FORMAT_R8_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                Some(plane(
                    half_w,
                    h,
                    DXGI_FORMAT_R8_UNORM,
                    plane2.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride2,
                )),
            ],
            PixelFormat::Yuv444p => [
                Some(plane(w, h, DXGI_FORMAT_R8_UNORM, plane0, stride0)),
                Some(plane(
                    w,
                    h,
                    DXGI_FORMAT_R8_UNORM,
                    plane1.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride1,
                )),
                Some(plane(
                    w,
                    h,
                    DXGI_FORMAT_R8_UNORM,
                    plane2.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?,
                    stride2,
                )),
            ],
        };

        for (slot, spec) in specs.into_iter().enumerate() {
            let Some(PlaneUploadSpec {
                width: pw,
                height: ph,
                format: fmt,
                bytes,
                stride,
            }) = spec
            else {
                self.sw_planes[slot] = None;
                continue;
            };
            let min_bytes = (stride as usize).saturating_mul(ph as usize);
            let row_bytes = pw.saturating_mul(bytes_per_pixel(fmt));
            if stride == 0 || stride < row_bytes || bytes.len() < min_bytes {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            let needs_alloc = match &self.sw_planes[slot] {
                Some(p) => p.width != pw || p.height != ph || p.format != fmt,
                None => true,
            };
            if needs_alloc {
                self.sw_planes[slot] = Some(create_plane_texture(self.gpu.device(), pw, ph, fmt)?);
            }
            if let Some(plane) = &self.sw_planes[slot] {
                let turn = self.gpu.turn();
                upload_texture_2d(&turn, &plane.texture, bytes, stride);
            }
        }
        Ok(())
    }
}

impl VideoSink for VideoPresenter {
    fn configure(&mut self, width: u32, height: u32, color: ColorDescriptor) {
        self.video_width = width;
        self.video_height = height;
        self.color = color;
    }

    fn set_aspect_mode(&mut self, mode: AspectRatioMode) {
        self.aspect_mode = mode;
    }

    fn clear(&mut self) {
        self.video_width = 0;
        self.video_height = 0;
        let _ = self.clear_to_black();
    }
}

fn create_backbuffer_rtv(
    device: &ID3D11Device,
    swap_chain: &IDXGISwapChain1,
) -> Result<ID3D11RenderTargetView> {
    // SAFETY: Fetches backbuffer 0 of the live flip-model swapchain.
    let backbuffer: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0) }?;
    let mut rtv = None;
    // SAFETY: Creates an RTV covering backbuffer 0; backbuffer COM ref drops at function end.
    unsafe {
        device.CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))?;
    }
    rtv.ok_or_else(|| Error::from_hresult(E_INVALIDARG))
}

fn create_2d_srv(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
) -> Result<ID3D11ShaderResourceView> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    };
    let mut srv = None;
    // SAFETY: Creates a 2D SRV on a live texture with a compatible plane view format.
    unsafe {
        device.CreateShaderResourceView(texture, Some(&desc), Some(&mut srv))?;
    }
    srv.ok_or_else(|| Error::from_hresult(E_INVALIDARG))
}

fn create_plane_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<PlaneTexture> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: Allocates a persistent default-usage plane texture on `device`.
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    let texture = texture.ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    let srv = create_2d_srv(device, &texture, format)?;
    Ok(PlaneTexture {
        texture,
        srv,
        width,
        height,
        format,
    })
}

fn upload_texture_2d(
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    bytes: &[u8],
    row_pitch: u32,
) {
    // SAFETY: Caller verified `bytes.len() >= row_pitch * height` for this texture.
    unsafe {
        context.UpdateSubresource(
            texture,
            0,
            None,
            bytes.as_ptr().cast::<c_void>(),
            row_pitch,
            0,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_presenter_presents_yuv_nv12_hw_pool_and_resizes_offscreen() {
        let Ok(mut presenter) = VideoPresenter::new(640, 360, true) else {
            // Headless environment without hardware D3D11 adapter.
            return;
        };
        assert_eq!(presenter.output_size(), (640, 360));
        assert!(presenter.waitable_handle().is_some());

        // 16:9 video in 640x480 container -> letterboxed cleanly to 640x360 at y=60.
        presenter.resize(640, 480).expect("resize swapchain");
        assert_eq!(presenter.output_size(), (640, 480));
        presenter.configure(1920, 1080, ColorDescriptor::hdr10_pq());
        let vp = presenter.active_viewport();
        assert!((vp.width - 640.0).abs() < 0.1);
        assert!((vp.height - 360.0).abs() < 0.1);
        assert!((vp.y - 60.0).abs() < 0.1);

        // Forced 4:3 in 640x480 fills the container with zero bars.
        presenter.set_aspect_mode(AspectRatioMode::Ratio4x3);
        let vp43 = presenter.active_viewport();
        assert!((vp43.width - 640.0).abs() < 0.1);
        assert!((vp43.height - 480.0).abs() < 0.1);
        presenter.set_aspect_mode(AspectRatioMode::Auto);

        // Present synthetic software YUV420P frame (128x72).
        let y_plane = vec![128u8; 128 * 72];
        let u_plane = vec![128u8; 64 * 36];
        let v_plane = vec![128u8; 64 * 36];
        presenter
            .present_frame(
                &VideoFrameSurface::SoftwarePlanes {
                    plane0: &y_plane,
                    stride0: 128,
                    plane1: Some(&u_plane),
                    stride1: 64,
                    plane2: Some(&v_plane),
                    stride2: 64,
                    width: 128,
                    height: 72,
                    format: PixelFormat::Yuv420p,
                },
                ColorDescriptor::sdr_bt709(),
                0,
            )
            .expect("present YUV420P frame");

        // Present synthetic software NV12 frame (128x72).
        let uv_plane = vec![128u8; 128 * 36];
        presenter
            .present_frame(
                &VideoFrameSurface::SoftwarePlanes {
                    plane0: &y_plane,
                    stride0: 128,
                    plane1: Some(&uv_plane),
                    stride1: 128,
                    plane2: None,
                    stride2: 0,
                    width: 128,
                    height: 72,
                    format: PixelFormat::Nv12,
                },
                ColorDescriptor::sdr_bt709(),
                0,
            )
            .expect("present NV12 software frame");
        // Resizing and redrawing from retained GPU planes works without re-uploading CPU pixels.
        presenter
            .resize(800, 450)
            .expect("resize after software frame");
        assert!(
            presenter
                .re_present_last()
                .expect("redraw software frame from VRAM")
        );

        // Present a multi-slice macroblock-padded NV12 hardware texture (simulating a D3D11VA DPB
        // pool: 128x80 backing surface for 128x72 active video, ArraySize = 2, slice 1).
        let hw_desc = D3D11_TEXTURE2D_DESC {
            Width: 128,
            Height: 80,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let mut hw_tex = None;
        // SAFETY: Creates a hardware NV12 texture array on the presenter's own device.
        let created = unsafe {
            presenter
                .device()
                .CreateTexture2D(&hw_desc, None, Some(&mut hw_tex))
        };
        if created.is_ok()
            && let Some(texture) = hw_tex
        {
            presenter
                .present_frame(
                    &VideoFrameSurface::HardwareTexture {
                        texture: &texture,
                        array_slice: 1,
                        width: 128,
                        height: 72,
                        format: PixelFormat::Nv12,
                    },
                    ColorDescriptor::sdr_bt709(),
                    0,
                )
                .expect("present D3D11VA texture-array slice");
            presenter.resize(960, 540).expect("resize after hw frame");
            assert!(
                presenter
                    .re_present_last()
                    .expect("redraw D3D11VA scratch frame from VRAM")
            );
        }

        // Clear to black cleanly on idle and forget retained GPU frame.
        presenter.clear();
        assert!(!presenter.re_present_last().expect("no frame after clear"));
        assert_eq!(presenter.active_viewport().width, 960.0);
    }
}
