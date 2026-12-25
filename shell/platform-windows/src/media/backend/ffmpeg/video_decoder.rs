//! Hardware `D3D11VA` video decoder with automatic per-stream software fallback and zero-copy
//! frame extraction into [`crate::media::VideoFrameSurface`].

#![allow(dead_code)]

use std::sync::{Arc, Mutex, PoisonError};

use media_core::{
    ColorDescriptor, DecodeLimits, DecoderMode, FallbackReason, MediaError, PixelFormat,
    SeekGeneration, VideoFrameMeta,
};
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010};
use windows::Win32::Media::MediaFoundation::IMFSample;
use windows::core::Interface;

use super::demuxer::estimate_dpb_bytes;
use super::ffi::{AVCodecParameters, AVRational, FfmpegApi};
use super::wrappers::{
    AvFrame, AvPacket, CodecContext, HwDeviceContext, ReceiveStatus, map_pixel_format,
    rescale_to_us,
};
use crate::media::video_pipeline::VideoFrameSurface;

/// Conservative reference-frame count used to estimate DPB footprint against [`DecodeLimits`].
const CONSERVATIVE_DPB_REFS: u32 = 16;

/// Pure per-stream hardware-to-software fallback state machine (prevents infinite reopen loops).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FallbackPolicy {
    mode: DecoderMode,
    fallen_back: bool,
}

impl FallbackPolicy {
    /// Chooses the initial decode mode from user preferences and GPU video capability.
    pub(crate) const fn initial(allow_hardware_decode: bool, has_d3d11_video_device: bool) -> Self {
        if !allow_hardware_decode {
            Self {
                mode: DecoderMode::SoftwareConfigured,
                fallen_back: false,
            }
        } else if !has_d3d11_video_device {
            Self {
                mode: DecoderMode::SoftwareFallback {
                    reason: FallbackReason::DeviceInitFailed,
                },
                fallen_back: true,
            }
        } else {
            Self {
                mode: DecoderMode::HardwareD3d11Va,
                fallen_back: false,
            }
        }
    }

    pub(crate) const fn mode(self) -> DecoderMode {
        self.mode
    }

    pub(crate) const fn is_hardware(self) -> bool {
        matches!(self.mode, DecoderMode::HardwareD3d11Va)
    }

    /// Transitions from hardware to software once with `reason`. Returns `false` if already in
    /// software mode so a broken bitstream never loops infinitely.
    pub(crate) fn trigger_fallback(&mut self, reason: FallbackReason) -> bool {
        if self.fallen_back || !self.is_hardware() {
            return false;
        }
        self.fallen_back = true;
        self.mode = DecoderMode::SoftwareFallback { reason };
        true
    }
}

/// Validates a video stream's dimensions and estimated DPB memory against [`DecodeLimits`].
pub(crate) fn validate_video_stream_limits(
    width: u32,
    height: u32,
    bit_depth: u8,
    limits: &DecodeLimits,
) -> Result<(), MediaError> {
    if !limits.accepts_dimensions(width, height) {
        return Err(MediaError::StreamLimitExceeded {
            detail: format!(
                "video frame {width}x{height} exceeds limit {}x{}",
                limits.max_width, limits.max_height
            ),
        });
    }
    let estimated_dpb = estimate_dpb_bytes(width, height, bit_depth, CONSERVATIVE_DPB_REFS);
    if estimated_dpb > limits.max_dpb_bytes {
        return Err(MediaError::StreamLimitExceeded {
            detail: format!(
                "estimated DPB size ({estimated_dpb} bytes) exceeds limit ({} bytes)",
                limits.max_dpb_bytes
            ),
        });
    }
    Ok(())
}

/// Bounded pool of reusable CPU NV12 frame buffers eliminating per-frame 3-12 MB heap churn
/// during software fallback decoding (e.g. Media Foundation software NV12).
#[derive(Clone, Default)]
pub struct Nv12BufferPool {
    buffers: Arc<Mutex<Vec<Vec<u8>>>>,
    max_buffers: usize,
}

impl Nv12BufferPool {
    pub fn new(max_buffers: usize) -> Self {
        let cap = max_buffers.max(1);
        Self {
            buffers: Arc::new(Mutex::new(Vec::with_capacity(cap))),
            max_buffers: cap,
        }
    }

    pub fn acquire(&self) -> Vec<u8> {
        self.buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .unwrap_or_default()
    }

    pub fn recycle(&self, mut buf: Vec<u8>) {
        if buf.capacity() == 0 {
            return;
        }
        buf.clear();
        let mut pool = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < self.max_buffers {
            pool.push(buf);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// Decoded video frame backing payload owned until presentation finishes.
enum DecodedPayload {
    HardwareD3d11 {
        texture: ID3D11Texture2D,
        array_slice: u32,
        // Keeps the FFmpeg DPB pool slot alive while the presenter copies/samples `texture`.
        _frame: AvFrame,
    },
    HardwareD3d11Mf {
        texture: ID3D11Texture2D,
        array_slice: u32,
        // Keeps the Media Foundation DXVA sample slot locked until presentation completes.
        _sample: IMFSample,
    },
    Software {
        frame: AvFrame,
    },
    OwnedNv12 {
        data: Vec<u8>,
        stride: u32,
        uv_offset: usize,
        pool: Option<Nv12BufferPool>,
    },
}

/// Owned decoded video frame ready for [`media_core::FrameScheduler`] and [`crate::media::VideoPresenter`].
pub struct DecodedVideoFrame {
    pub meta: VideoFrameMeta,
    payload: DecodedPayload,
}

impl Drop for DecodedVideoFrame {
    fn drop(&mut self) {
        if let DecodedPayload::OwnedNv12 {
            data,
            pool: Some(pool),
            ..
        } = &mut self.payload
        {
            pool.recycle(std::mem::take(data));
        }
    }
}

// SAFETY: `ID3D11Texture2D` lives on Mako's multithread-protected `ID3D11Device` (`Gpu::alone_video`),
// `IMFSample` is MTA COM-refcounted, and `AvFrame` owns refcounted buffers; ownership transfers
// cleanly from the decode thread to the presentation thread with no aliased mutable access.
unsafe impl Send for DecodedVideoFrame {}

impl DecodedVideoFrame {
    /// Creates an owned CPU `NV12` frame produced by a non-FFmpeg backend (such as Windows
    /// Media Foundation).
    pub fn from_nv12(meta: VideoFrameMeta, data: Vec<u8>, stride: u32, uv_offset: usize) -> Self {
        Self {
            meta,
            payload: DecodedPayload::OwnedNv12 {
                data,
                stride,
                uv_offset,
                pool: None,
            },
        }
    }

    /// Creates a pooled CPU `NV12` frame whose backing `Vec<u8>` returns to `pool` on drop.
    pub fn from_pooled_nv12(
        meta: VideoFrameMeta,
        data: Vec<u8>,
        stride: u32,
        uv_offset: usize,
        pool: Nv12BufferPool,
    ) -> Self {
        Self {
            meta,
            payload: DecodedPayload::OwnedNv12 {
                data,
                stride,
                uv_offset,
                pool: Some(pool),
            },
        }
    }

    /// Creates a zero-copy D3D11 hardware-decoded frame backed by a Media Foundation `IMFSample`.
    pub fn from_d3d11_mf(
        meta: VideoFrameMeta,
        texture: ID3D11Texture2D,
        array_slice: u32,
        sample: IMFSample,
    ) -> Self {
        Self {
            meta,
            payload: DecodedPayload::HardwareD3d11Mf {
                texture,
                array_slice,
                _sample: sample,
            },
        }
    }

    /// Borrows this decoded frame as a [`VideoFrameSurface`] without copying plane bytes.
    pub fn as_surface(&self) -> Option<VideoFrameSurface<'_>> {
        match &self.payload {
            DecodedPayload::OwnedNv12 {
                data,
                stride,
                uv_offset,
                ..
            } => {
                let w = self.meta.width;
                let h = self.meta.height;
                let y_len = (*stride as usize).checked_mul(h as usize)?;
                let uv_len = (*stride as usize).checked_mul(h.div_ceil(2) as usize)?;
                if y_len > *uv_offset || uv_offset.checked_add(uv_len)? > data.len() {
                    return None;
                }
                Some(VideoFrameSurface::SoftwarePlanes {
                    plane0: &data[..y_len],
                    stride0: *stride,
                    plane1: Some(&data[*uv_offset..*uv_offset + uv_len]),
                    stride1: *stride,
                    plane2: None,
                    stride2: 0,
                    width: w,
                    height: h,
                    format: PixelFormat::Nv12,
                })
            }
            DecodedPayload::HardwareD3d11 {
                texture,
                array_slice,
                ..
            }
            | DecodedPayload::HardwareD3d11Mf {
                texture,
                array_slice,
                ..
            } => Some(VideoFrameSurface::HardwareTexture {
                texture,
                array_slice: *array_slice,
                width: self.meta.width,
                height: self.meta.height,
                format: self.meta.format,
            }),
            DecodedPayload::Software { frame } => {
                let w = self.meta.width;
                let h = self.meta.height;
                let half_h = h.div_ceil(2);
                let plane_slice = |idx: usize, rows: u32| -> Option<(&[u8], u32)> {
                    let ptr = frame.data_ptr(idx);
                    let stride = frame.linesize(idx);
                    if ptr.is_null() || stride <= 0 {
                        return None;
                    }
                    let stride = stride as u32;
                    let len = (stride as usize).checked_mul(rows as usize)?;
                    // SAFETY: `frame` owns valid refcounted plane memory of at least `stride * rows` bytes.
                    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
                    Some((slice, stride))
                };

                match self.meta.format {
                    PixelFormat::Bgra8 => {
                        let (p0, s0) = plane_slice(0, h)?;
                        Some(VideoFrameSurface::SoftwarePlanes {
                            plane0: p0,
                            stride0: s0,
                            plane1: None,
                            stride1: 0,
                            plane2: None,
                            stride2: 0,
                            width: w,
                            height: h,
                            format: self.meta.format,
                        })
                    }
                    PixelFormat::Nv12 | PixelFormat::P010 => {
                        let (p0, s0) = plane_slice(0, h)?;
                        let (p1, s1) = plane_slice(1, half_h)?;
                        Some(VideoFrameSurface::SoftwarePlanes {
                            plane0: p0,
                            stride0: s0,
                            plane1: Some(p1),
                            stride1: s1,
                            plane2: None,
                            stride2: 0,
                            width: w,
                            height: h,
                            format: self.meta.format,
                        })
                    }
                    PixelFormat::Yuv420p | PixelFormat::Yuv420p10 => {
                        let (p0, s0) = plane_slice(0, h)?;
                        let (p1, s1) = plane_slice(1, half_h)?;
                        let (p2, s2) = plane_slice(2, half_h)?;
                        Some(VideoFrameSurface::SoftwarePlanes {
                            plane0: p0,
                            stride0: s0,
                            plane1: Some(p1),
                            stride1: s1,
                            plane2: Some(p2),
                            stride2: s2,
                            width: w,
                            height: h,
                            format: self.meta.format,
                        })
                    }
                    PixelFormat::Yuv422p | PixelFormat::Yuv444p => {
                        let (p0, s0) = plane_slice(0, h)?;
                        let (p1, s1) = plane_slice(1, h)?;
                        let (p2, s2) = plane_slice(2, h)?;
                        Some(VideoFrameSurface::SoftwarePlanes {
                            plane0: p0,
                            stride0: s0,
                            plane1: Some(p1),
                            stride1: s1,
                            plane2: Some(p2),
                            stride2: s2,
                            width: w,
                            height: h,
                            format: self.meta.format,
                        })
                    }
                }
            }
        }
    }
}

/// FFmpeg video decoder with zero-copy `D3D11VA` acceleration and automatic software fallback.
pub(crate) struct VideoDecoder {
    api: Arc<FfmpegApi>,
    codecpar: *const AVCodecParameters,
    time_base: AVRational,
    stream_color: ColorDescriptor,
    limits: DecodeLimits,
    policy: FallbackPolicy,
    _hw_device: Option<HwDeviceContext>,
    codec: CodecContext,
}

/// Stream parameters required to open a [`VideoDecoder`].
pub(crate) struct VideoStreamConfig {
    pub codecpar: *const AVCodecParameters,
    pub time_base: AVRational,
    pub width: u32,
    pub height: u32,
    pub color: ColorDescriptor,
    pub limits: DecodeLimits,
}

// SAFETY: `VideoDecoder` is owned exclusively by the session's video decode worker while the
// parent `Demuxer` (which owns `codecpar`) remains alive.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// Opens a video decoder for `cfg`, attempting `D3D11VA` on `d3d11_device` when allowed
    /// and falling back automatically to multi-threaded software decoding on failure.
    pub(crate) fn open(
        api: Arc<FfmpegApi>,
        cfg: VideoStreamConfig,
        d3d11_device: Option<&ID3D11Device>,
    ) -> Result<Self, MediaError> {
        validate_video_stream_limits(cfg.width, cfg.height, cfg.color.bit_depth, &cfg.limits)?;

        let mut policy =
            FallbackPolicy::initial(cfg.limits.allow_hardware_decode, d3d11_device.is_some());

        let (hw_device, codec) = if policy.is_hardware()
            && let Some(device) = d3d11_device
        {
            match HwDeviceContext::from_d3d11_device(Arc::clone(&api), device).and_then(|hw| {
                let codec = CodecContext::open(Arc::clone(&api), cfg.codecpar, Some(&hw), 1)?;
                Ok((hw, codec))
            }) {
                Ok((hw, codec)) => (Some(hw), codec),
                Err(_) => {
                    policy.trigger_fallback(FallbackReason::DeviceInitFailed);
                    let sw = CodecContext::open(Arc::clone(&api), cfg.codecpar, None, 0)?;
                    (None, sw)
                }
            }
        } else {
            let sw = CodecContext::open(Arc::clone(&api), cfg.codecpar, None, 0)?;
            (None, sw)
        };

        Ok(Self {
            api,
            codecpar: cfg.codecpar,
            time_base: cfg.time_base,
            stream_color: cfg.color,
            limits: cfg.limits,
            policy,
            _hw_device: hw_device,
            codec,
        })
    }

    pub(crate) const fn mode(&self) -> DecoderMode {
        self.policy.mode()
    }

    /// Flushes internal DPB / B-frame reorder buffers after a seek.
    pub(crate) fn flush(&mut self) {
        self.codec.flush();
    }

    /// Decodes one compressed packet (or passes `None` to drain buffered B-frames on EOF).
    ///
    /// Returns `Ok(true)` if the decoder reached clean EOF after draining, or `Ok(false)` otherwise.
    /// Automatically falls back from `D3D11VA` to software decoding once on hardware decode errors.
    pub(crate) fn decode_packet(
        &mut self,
        packet: Option<&AvPacket>,
        generation: SeekGeneration,
        out: &mut Vec<DecodedVideoFrame>,
    ) -> Result<bool, MediaError> {
        if let Err(err) = self.codec.send_packet(packet) {
            if self.try_software_fallback(FallbackReason::DecodeError)? {
                let _ = self.codec.send_packet(packet)?;
            } else {
                return Err(err);
            }
        }

        loop {
            let mut frame = AvFrame::new(Arc::clone(&self.api))?;
            match self.codec.receive_frame(&mut frame) {
                Ok(ReceiveStatus::FrameReady) => {
                    let converted = self.extract_frame(frame, generation);
                    match converted {
                        Ok(decoded) => out.push(decoded),
                        Err(err) if self.policy.is_hardware() => {
                            if self.try_software_fallback(FallbackReason::UnsupportedProfile)? {
                                // Retry the triggering packet on the new software decoder.
                                if packet.is_some() {
                                    let _ = self.codec.send_packet(packet)?;
                                }
                                continue;
                            }
                            return Err(err);
                        }
                        Err(err) => return Err(err),
                    }
                }
                Ok(ReceiveStatus::NeedMoreInput) => return Ok(false),
                Ok(ReceiveStatus::EndOfStream) => return Ok(true),
                Err(err) => {
                    if self.try_software_fallback(FallbackReason::DecodeError)? {
                        if packet.is_some() {
                            let _ = self.codec.send_packet(packet)?;
                        }
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    fn try_software_fallback(&mut self, reason: FallbackReason) -> Result<bool, MediaError> {
        if !self.policy.trigger_fallback(reason) {
            return Ok(false);
        }
        self._hw_device = None;
        self.codec = CodecContext::open(Arc::clone(&self.api), self.codecpar, None, 0)?;
        Ok(true)
    }

    fn extract_frame(
        &self,
        frame: AvFrame,
        generation: SeekGeneration,
    ) -> Result<DecodedVideoFrame, MediaError> {
        let width = frame.width();
        let height = frame.height();
        if !self.limits.accepts_dimensions(width, height) {
            return Err(MediaError::StreamLimitExceeded {
                detail: format!(
                    "decoded frame {width}x{height} exceeds safety limit {}x{}",
                    self.limits.max_width, self.limits.max_height
                ),
            });
        }

        let pts_us = rescale_to_us(frame.best_effort_timestamp(), self.time_base).unwrap_or(0);
        let duration_us = (frame.duration() > 0)
            .then(|| rescale_to_us(frame.duration(), self.time_base))
            .flatten();

        let av_fmt = frame.format();
        if av_fmt == self.api.pix_fmts.d3d11 {
            let raw_tex = frame.data_ptr(0).cast::<std::ffi::c_void>();
            if raw_tex.is_null() {
                return Err(MediaError::DecodeFailed {
                    detail: "D3D11VA frame has null ID3D11Texture2D pointer".into(),
                });
            }
            let array_slice = frame.data_ptr(1) as usize as u32;
            // SAFETY: For `AV_PIX_FMT_D3D11`, `AVFrame.data[0]` is a live `ID3D11Texture2D*`
            // owned by `frame`; `from_raw_borrowed` borrows it without stealing ownership so
            // `.clone()` takes a balanced COM reference.
            let texture: ID3D11Texture2D = unsafe {
                ID3D11Texture2D::from_raw_borrowed(&raw_tex)
                    .ok_or_else(|| MediaError::DecodeFailed {
                        detail: "failed to borrow ID3D11Texture2D from D3D11VA frame".into(),
                    })?
                    .clone()
            };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: Plain read of live texture description.
            unsafe { texture.GetDesc(&mut desc) };
            let pixel_format = match desc.Format {
                DXGI_FORMAT_NV12 => PixelFormat::Nv12,
                DXGI_FORMAT_P010 => PixelFormat::P010,
                other => {
                    return Err(MediaError::UnsupportedFormat {
                        detail: format!("unsupported D3D11VA DXGI_FORMAT ({})", other.0),
                    });
                }
            };
            let color = merge_color(
                frame.color_descriptor(pixel_format.bit_depth()),
                self.stream_color,
                width,
                height,
            );
            return Ok(DecodedVideoFrame {
                meta: VideoFrameMeta {
                    pts_us,
                    duration_us,
                    generation,
                    width,
                    height,
                    format: pixel_format,
                    color,
                },
                payload: DecodedPayload::HardwareD3d11 {
                    texture,
                    array_slice,
                    _frame: frame,
                },
            });
        }

        let pixel_format = map_pixel_format(av_fmt, &self.api.pix_fmts).ok_or_else(|| {
            MediaError::UnsupportedFormat {
                detail: format!("unsupported decoded video AVPixelFormat={av_fmt}"),
            }
        })?;
        let color = merge_color(
            frame.color_descriptor(pixel_format.bit_depth()),
            self.stream_color,
            width,
            height,
        );
        Ok(DecodedVideoFrame {
            meta: VideoFrameMeta {
                pts_us,
                duration_us,
                generation,
                width,
                height,
                format: pixel_format,
                color,
            },
            payload: DecodedPayload::Software { frame },
        })
    }
}

fn merge_color(
    frame_color: ColorDescriptor,
    stream_color: ColorDescriptor,
    width: u32,
    height: u32,
) -> ColorDescriptor {
    let mut out = frame_color;
    if matches!(out.primaries, media_core::ColorPrimaries::Unspecified) {
        out.primaries = stream_color.primaries;
    }
    if matches!(out.transfer, media_core::ColorTransfer::Unspecified) {
        out.transfer = stream_color.transfer;
    }
    if matches!(out.space, media_core::ColorSpace::Unspecified) {
        out.space = stream_color.space;
    }
    if out.hdr_metadata.is_none() {
        out.hdr_metadata = stream_color.hdr_metadata;
    }
    out.resolved_for_dimensions(width, height)
}

#[cfg(test)]
mod tests {
    use media_core::{ColorPrimaries, ColorRange, ColorSpace, ColorTransfer};

    use super::*;

    #[test]
    fn fallback_policy_transitions_once_per_stream_and_respects_user_setting() {
        let mut hw = FallbackPolicy::initial(true, true);
        assert_eq!(hw.mode(), DecoderMode::HardwareD3d11Va);
        assert!(hw.is_hardware());
        assert!(hw.trigger_fallback(FallbackReason::UnsupportedProfile));
        assert_eq!(
            hw.mode(),
            DecoderMode::SoftwareFallback {
                reason: FallbackReason::UnsupportedProfile,
            }
        );
        assert!(!hw.is_hardware());
        // Second fallback attempt is rejected to prevent reopen loops on corrupt bitstreams.
        assert!(!hw.trigger_fallback(FallbackReason::DecodeError));
        assert_eq!(
            hw.mode(),
            DecoderMode::SoftwareFallback {
                reason: FallbackReason::UnsupportedProfile,
            }
        );

        let mut no_dev = FallbackPolicy::initial(true, false);
        assert_eq!(
            no_dev.mode(),
            DecoderMode::SoftwareFallback {
                reason: FallbackReason::DeviceInitFailed,
            }
        );
        assert!(!no_dev.trigger_fallback(FallbackReason::DecodeError));

        let mut sw_only = FallbackPolicy::initial(false, true);
        assert_eq!(sw_only.mode(), DecoderMode::SoftwareConfigured);
        assert!(!sw_only.trigger_fallback(FallbackReason::DecodeError));
    }

    #[test]
    fn video_stream_limits_accept_4k_hdr_and_reject_oversized_or_hostile_dpb() {
        let limits = DecodeLimits::default();
        assert!(validate_video_stream_limits(1920, 1080, 8, &limits).is_ok());
        assert!(validate_video_stream_limits(3840, 2160, 10, &limits).is_ok());

        // Zero dimensions or beyond max_width/max_height rejected.
        assert!(matches!(
            validate_video_stream_limits(0, 1080, 8, &limits),
            Err(MediaError::StreamLimitExceeded { .. })
        ));
        assert!(matches!(
            validate_video_stream_limits(16_384, 8_192, 8, &limits),
            Err(MediaError::StreamLimitExceeded { .. })
        ));

        // Tight DPB ceiling rejects even 1080p stream.
        let tight = DecodeLimits {
            max_dpb_bytes: 16 * 1024 * 1024,
            ..DecodeLimits::default()
        };
        assert!(matches!(
            validate_video_stream_limits(1920, 1080, 8, &tight),
            Err(MediaError::StreamLimitExceeded { .. })
        ));
    }

    #[test]
    fn merge_color_inherits_stream_hdr_and_resolves_unspecified_by_resolution() {
        let frame_unspecified = ColorDescriptor {
            primaries: ColorPrimaries::Unspecified,
            transfer: ColorTransfer::Unspecified,
            space: ColorSpace::Unspecified,
            range: ColorRange::Limited,
            bit_depth: 10,
            hdr_metadata: None,
        };
        let merged_hdr = merge_color(frame_unspecified, ColorDescriptor::hdr10_pq(), 3840, 2160);
        assert_eq!(merged_hdr.primaries, ColorPrimaries::Bt2020);
        assert_eq!(merged_hdr.transfer, ColorTransfer::Smpte2084Pq);
        assert_eq!(merged_hdr.space, ColorSpace::Bt2020Ncl);

        // Unspecified frame + unspecified stream resolves to BT.601 for SD and BT.709 for HD.
        let unspec = ColorDescriptor {
            primaries: ColorPrimaries::Unspecified,
            transfer: ColorTransfer::Unspecified,
            space: ColorSpace::Unspecified,
            range: ColorRange::Limited,
            bit_depth: 8,
            hdr_metadata: None,
        };
        assert_eq!(
            merge_color(unspec, unspec, 640, 480).space,
            ColorSpace::Bt601
        );
        assert_eq!(
            merge_color(unspec, unspec, 1920, 1080).space,
            ColorSpace::Bt709
        );
    }
}
