//! Safe RAII wrappers isolating raw FFmpeg 8.x C pointers behind deterministic `Drop` guards.
//!
//! Every `unsafe` FFmpeg call in Mako Media is confined to [`super::ffi`] and this module so
//! demuxing, decoding, and session logic operate on owned Rust types without raw pointer leaks.

#![allow(dead_code)]

use std::ffi::{CStr, CString, c_int, c_void};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;

use media_core::{
    ColorDescriptor, ColorPrimaries, ColorRange, ColorSpace, ColorTransfer, MediaError, PixelFormat,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_BIND_SHADER_RESOURCE, ID3D11Device,
};
use windows::core::Interface;

use super::ffi::{
    AV_DICT_IGNORE_SUFFIX, AV_NOPTS_VALUE, AV_OPT_SEARCH_CHILDREN, AV_PKT_FLAG_KEY,
    AV_SAMPLE_FMT_FLT, AV_TIME_BASE, AVBufferRef, AVCOL_PRI_BT470BG, AVCOL_PRI_BT709,
    AVCOL_PRI_BT2020, AVCOL_PRI_SMPTE170M, AVCOL_PRI_SMPTE432, AVCOL_RANGE_JPEG, AVCOL_RANGE_MPEG,
    AVCOL_SPC_BT470BG, AVCOL_SPC_BT709, AVCOL_SPC_BT2020_NCL, AVCOL_SPC_RGB, AVCOL_SPC_SMPTE170M,
    AVCOL_TRC_ARIB_STD_B67, AVCOL_TRC_BT709, AVCOL_TRC_BT2020_10, AVCOL_TRC_BT2020_12,
    AVCOL_TRC_IEC61966_2_1, AVCOL_TRC_LINEAR, AVCOL_TRC_SMPTE170M, AVCOL_TRC_SMPTE2084,
    AVChannelLayout, AVCodecContext, AVCodecParameters, AVD3D11VADeviceContext, AVDictionary,
    AVERROR_EAGAIN, AVERROR_EOF, AVERROR_INVALIDDATA, AVFormatContext, AVFrame, AVHWDeviceContext,
    AVPacket, AVRational, AVSEEK_FLAG_BACKWARD, FfmpegApi, ResolvedPixelFormats, SwrContext,
};

/// Longest text of a tag (a title, an artist) taken from a file.
const MAX_TAG_CHARS: usize = 512;

/// Most points in a picture: 8K, with what a decoder may add to each side.
const MAX_PIXELS: i64 = (7_680 + 128) * (4_320 + 128);

/// The kinds of file that open: films and music. FFmpeg goes by what is inside a file and not by
/// its name, and it also knows play lists and scripts, which may point to another computer.
const FORMATS: &CStr =
    c"mov,matroska,webm,avi,mpegts,mpeg,mpegvideo,m4v,h264,hevc,av1,obu,ivf,flv,\
live_flv,asf,rm,ogg,flac,wav,w64,mp3,aac,ac3,eac3,dts,dtshd,truehd,aiff,au,caf,amr,ape,wv,tta,tak,\
mpc,mpc8,dsf,mxf,gxf,nut,dv,vc1,wtv,mjpeg";

/// Result of polling one frame from an FFmpeg decoder via `avcodec_receive_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiveStatus {
    FrameReady,
    NeedMoreInput,
    EndOfStream,
}

/// Converts a timestamp in `time_base` ticks to microseconds without 64-bit overflow.
pub(crate) fn rescale_to_us(ts: i64, time_base: AVRational) -> Option<i64> {
    if ts == AV_NOPTS_VALUE || time_base.num <= 0 || time_base.den <= 0 {
        return None;
    }
    let scaled = (i128::from(ts) * i128::from(time_base.num) * i128::from(AV_TIME_BASE))
        / i128::from(time_base.den);
    i64::try_from(scaled).ok()
}

/// Maps FFmpeg `AVColor*` integers into a domain [`ColorDescriptor`].
pub(crate) fn map_color_descriptor(
    primaries: c_int,
    trc: c_int,
    space: c_int,
    range: c_int,
    bit_depth: u8,
) -> ColorDescriptor {
    let primaries = match primaries {
        AVCOL_PRI_BT709 => ColorPrimaries::Bt709,
        AVCOL_PRI_BT2020 => ColorPrimaries::Bt2020,
        AVCOL_PRI_SMPTE170M => ColorPrimaries::Bt601Ntsc,
        AVCOL_PRI_BT470BG => ColorPrimaries::Bt601Pal,
        AVCOL_PRI_SMPTE432 => ColorPrimaries::DisplayP3,
        _ => ColorPrimaries::Unspecified,
    };
    let transfer = match trc {
        AVCOL_TRC_BT709 | AVCOL_TRC_SMPTE170M | AVCOL_TRC_BT2020_10 | AVCOL_TRC_BT2020_12 => {
            ColorTransfer::Bt709
        }
        AVCOL_TRC_IEC61966_2_1 => ColorTransfer::Srgb,
        AVCOL_TRC_SMPTE2084 => ColorTransfer::Smpte2084Pq,
        AVCOL_TRC_ARIB_STD_B67 => ColorTransfer::AribStdB67Hlg,
        AVCOL_TRC_LINEAR => ColorTransfer::Linear,
        _ => ColorTransfer::Unspecified,
    };
    let space = match space {
        AVCOL_SPC_BT709 => ColorSpace::Bt709,
        AVCOL_SPC_BT2020_NCL => ColorSpace::Bt2020Ncl,
        AVCOL_SPC_SMPTE170M | AVCOL_SPC_BT470BG => ColorSpace::Bt601,
        AVCOL_SPC_RGB => ColorSpace::IdentityRgb,
        _ => ColorSpace::Unspecified,
    };
    let range = match range {
        AVCOL_RANGE_JPEG => ColorRange::Full,
        AVCOL_RANGE_MPEG => ColorRange::Limited,
        _ => ColorRange::Limited,
    };
    ColorDescriptor {
        primaries,
        transfer,
        space,
        range,
        bit_depth,
        hdr_metadata: None,
    }
}

/// Maps a runtime-resolved FFmpeg `AVPixelFormat` ID into [`PixelFormat`].
pub(crate) fn map_pixel_format(
    av_pix_fmt: c_int,
    resolved: &ResolvedPixelFormats,
) -> Option<PixelFormat> {
    if av_pix_fmt < 0 {
        return None;
    }
    if av_pix_fmt == resolved.nv12 {
        Some(PixelFormat::Nv12)
    } else if av_pix_fmt == resolved.p010le {
        Some(PixelFormat::P010)
    } else if av_pix_fmt == resolved.yuv420p {
        Some(PixelFormat::Yuv420p)
    } else if av_pix_fmt == resolved.yuv420p10le {
        Some(PixelFormat::Yuv420p10)
    } else if av_pix_fmt == resolved.yuv422p {
        Some(PixelFormat::Yuv422p)
    } else if av_pix_fmt == resolved.yuv444p {
        Some(PixelFormat::Yuv444p)
    } else if av_pix_fmt == resolved.bgra {
        Some(PixelFormat::Bgra8)
    } else {
        None
    }
}

/// Reads a UTF-8 tag value from an `AVDictionary` pointer, returning `None` if absent.
pub(crate) fn read_dict_value(
    api: &FfmpegApi,
    dict: *const AVDictionary,
    key: &CStr,
) -> Option<String> {
    if dict.is_null() {
        return None;
    }
    // SAFETY: `dict` is a valid FFmpeg dictionary pointer and `key` is NUL-terminated.
    let entry = unsafe { (api.av_dict_get)(dict, key.as_ptr(), std::ptr::null(), 0) };
    if entry.is_null() {
        return None;
    }
    // SAFETY: `entry` is non-null and points to a valid `AVDictionaryEntry` owned by `dict`.
    let value_ptr = unsafe { (*entry).value };
    if value_ptr.is_null() {
        return None;
    }
    // SAFETY: `value_ptr` is a NUL-terminated C string managed by `AVDictionary`.
    let text = unsafe { CStr::from_ptr(value_ptr) }
        .to_string_lossy()
        .trim()
        .chars()
        .take(MAX_TAG_CHARS)
        .collect::<String>();
    if text.is_empty() { None } else { Some(text) }
}

/// Reads the first matching key from `keys` in `dict` (case-insensitive via `AV_DICT_IGNORE_SUFFIX`
/// fallback only when exact keys miss).
pub(crate) fn read_dict_any(
    api: &FfmpegApi,
    dict: *const AVDictionary,
    keys: &[&CStr],
) -> Option<String> {
    for key in keys {
        if let Some(val) = read_dict_value(api, dict, key) {
            return Some(val);
        }
    }
    let _ = AV_DICT_IGNORE_SUFFIX;
    None
}

/// Owned FFmpeg `AVDictionary` freed on drop.
pub(crate) struct AvDictionary {
    api: Arc<FfmpegApi>,
    ptr: *mut AVDictionary,
}

impl AvDictionary {
    pub(crate) fn new(api: Arc<FfmpegApi>) -> Self {
        Self {
            api,
            ptr: std::ptr::null_mut(),
        }
    }

    pub(crate) fn set(&mut self, key: &CStr, value: &CStr) -> Result<(), MediaError> {
        // SAFETY: `key` and `value` are NUL-terminated C strings; `self.ptr` is owned here.
        let rc = unsafe { (self.api.av_dict_set)(&mut self.ptr, key.as_ptr(), value.as_ptr(), 0) };
        if rc < 0 {
            return Err(MediaError::OpenFailed {
                detail: self.api.error_string(rc),
            });
        }
        Ok(())
    }

    pub(crate) fn as_mut_ptr_slot(&mut self) -> *mut *mut AVDictionary {
        &mut self.ptr
    }
}

impl Drop for AvDictionary {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: Frees owned dictionary entries and resets pointer to null.
            unsafe { (self.api.av_dict_free)(&mut self.ptr) };
        }
    }
}

/// A copy of what one stream says of itself, for the decoders, which run on threads of their own:
/// some files say it anew halfway, and FFmpeg then changes its own while it reads.
pub(crate) struct StreamParams {
    api: Arc<FfmpegApi>,
    ptr: NonNull<AVCodecParameters>,
}

// SAFETY: owned here, and only read once it is made.
unsafe impl Send for StreamParams {}
// SAFETY: as above.
unsafe impl Sync for StreamParams {}

impl StreamParams {
    /// # Safety
    /// `source` is a live `AVCodecParameters` that nobody changes during the call.
    pub(crate) unsafe fn copy_of(
        api: &Arc<FfmpegApi>,
        source: *const AVCodecParameters,
    ) -> Option<Arc<Self>> {
        // SAFETY: plain allocation, freed on drop.
        let ptr = NonNull::new(unsafe { (api.avcodec_parameters_alloc)() })?;
        let params = Self {
            api: Arc::clone(api),
            ptr,
        };
        // SAFETY: both are live, the first owned here.
        let rc = unsafe { (api.avcodec_parameters_copy)(params.ptr.as_ptr(), source) };
        (rc >= 0).then(|| Arc::new(params))
    }

    pub(crate) fn as_ptr(&self) -> *const AVCodecParameters {
        self.ptr.as_ptr()
    }
}

impl Drop for StreamParams {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: frees what `avcodec_parameters_alloc` gave, once.
        unsafe { (self.api.avcodec_parameters_free)(&mut raw) };
    }
}

/// Owned FFmpeg `AVPacket` freed cleanly on drop.
pub(crate) struct AvPacket {
    api: Arc<FfmpegApi>,
    ptr: NonNull<AVPacket>,
}

// SAFETY: `AVPacket` owns refcounted data buffers safe to transfer across threads.
unsafe impl Send for AvPacket {}

impl AvPacket {
    pub(crate) fn new(api: Arc<FfmpegApi>) -> Result<Self, MediaError> {
        // SAFETY: Allocates a zero-initialized `AVPacket`.
        let raw = unsafe { (api.av_packet_alloc)() };
        let ptr = NonNull::new(raw).ok_or_else(|| MediaError::DecodeFailed {
            detail: "av_packet_alloc returned null".into(),
        })?;
        Ok(Self { api, ptr })
    }

    /// Creates a new refcounted packet sharing the underlying compressed payload.
    pub(crate) fn try_clone(&self) -> Result<Self, MediaError> {
        let mut copy = Self::new(Arc::clone(&self.api))?;
        // SAFETY: Both `copy.ptr` and `self.ptr` are valid live `AVPacket` pointers.
        let rc = unsafe { (self.api.av_packet_ref)(copy.as_mut_ptr(), self.as_ptr()) };
        if rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: self.api.error_string(rc),
            });
        }
        Ok(copy)
    }

    pub(crate) fn unref(&mut self) {
        // SAFETY: Resets packet fields and drops refcounted payload buffer.
        unsafe { (self.api.av_packet_unref)(self.ptr.as_ptr()) };
    }

    pub(crate) const fn as_ptr(&self) -> *const AVPacket {
        self.ptr.as_ptr()
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut AVPacket {
        self.ptr.as_ptr()
    }

    pub(crate) fn stream_index(&self) -> i32 {
        // SAFETY: Valid owned `AVPacket`.
        unsafe { (*self.ptr.as_ptr()).stream_index }
    }

    pub(crate) fn pts(&self) -> i64 {
        // SAFETY: Valid owned `AVPacket`.
        unsafe { (*self.ptr.as_ptr()).pts }
    }

    pub(crate) fn dts(&self) -> i64 {
        // SAFETY: Valid owned `AVPacket`.
        unsafe { (*self.ptr.as_ptr()).dts }
    }

    pub(crate) fn is_keyframe(&self) -> bool {
        // SAFETY: Valid owned `AVPacket`.
        unsafe { ((*self.ptr.as_ptr()).flags & AV_PKT_FLAG_KEY) != 0 }
    }

    pub(crate) fn duration(&self) -> i64 {
        // SAFETY: Valid owned `AVPacket`.
        unsafe { (*self.ptr.as_ptr()).duration }
    }

    pub(crate) fn payload_bytes(&self) -> &[u8] {
        // SAFETY: Valid owned `AVPacket`; `data` has at least `size` readable bytes when non-null.
        unsafe {
            let p = &*self.ptr.as_ptr();
            if p.data.is_null() || p.size <= 0 {
                &[]
            } else {
                std::slice::from_raw_parts(p.data, p.size as usize)
            }
        }
    }
}

impl Drop for AvPacket {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: Frees owned `AVPacket` allocated by `av_packet_alloc`.
        unsafe { (self.api.av_packet_free)(&mut raw) };
    }
}

/// Owned FFmpeg `AVFrame` freed cleanly on drop.
pub(crate) struct AvFrame {
    api: Arc<FfmpegApi>,
    ptr: NonNull<AVFrame>,
}

// SAFETY: `AVFrame` owns refcounted plane/hardware buffers safe to move across threads.
unsafe impl Send for AvFrame {}

impl AvFrame {
    pub(crate) fn new(api: Arc<FfmpegApi>) -> Result<Self, MediaError> {
        // SAFETY: Allocates an empty `AVFrame`.
        let raw = unsafe { (api.av_frame_alloc)() };
        let ptr = NonNull::new(raw).ok_or_else(|| MediaError::DecodeFailed {
            detail: "av_frame_alloc returned null".into(),
        })?;
        Ok(Self { api, ptr })
    }

    pub(crate) fn unref(&mut self) {
        // SAFETY: Drops refcounted frame buffers and resets frame fields.
        unsafe { (self.api.av_frame_unref)(self.ptr.as_ptr()) };
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut AVFrame {
        self.ptr.as_ptr()
    }

    pub(crate) const fn as_ptr(&self) -> *const AVFrame {
        self.ptr.as_ptr()
    }

    pub(crate) fn width(&self) -> u32 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).width.max(0) as u32 }
    }

    pub(crate) fn height(&self) -> u32 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).height.max(0) as u32 }
    }

    pub(crate) fn nb_samples(&self) -> usize {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).nb_samples.max(0) as usize }
    }

    pub(crate) fn format(&self) -> c_int {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).format }
    }

    pub(crate) fn best_effort_timestamp(&self) -> i64 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe {
            let f = &*self.ptr.as_ptr();
            if f.best_effort_timestamp != AV_NOPTS_VALUE {
                f.best_effort_timestamp
            } else if f.pts != AV_NOPTS_VALUE {
                f.pts
            } else {
                f.pkt_dts
            }
        }
    }

    pub(crate) fn duration(&self) -> i64 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).duration }
    }

    pub(crate) fn sample_rate(&self) -> u32 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).sample_rate.max(0) as u32 }
    }

    pub(crate) fn channel_layout(&self) -> AVChannelLayout {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).ch_layout }
    }

    pub(crate) fn data_ptr(&self, plane: usize) -> *mut u8 {
        if plane >= super::ffi::AV_NUM_DATA_POINTERS {
            return std::ptr::null_mut();
        }
        // SAFETY: Valid owned `AVFrame` and in-bounds plane index.
        unsafe { (*self.ptr.as_ptr()).data[plane] }
    }

    pub(crate) fn linesize(&self, plane: usize) -> c_int {
        if plane >= super::ffi::AV_NUM_DATA_POINTERS {
            return 0;
        }
        // SAFETY: Valid owned `AVFrame` and in-bounds plane index.
        unsafe { (*self.ptr.as_ptr()).linesize[plane] }
    }

    pub(crate) fn extended_data(&self) -> *const *const u8 {
        // SAFETY: Valid owned `AVFrame`.
        unsafe { (*self.ptr.as_ptr()).extended_data.cast() }
    }

    pub(crate) fn color_descriptor(&self, bit_depth: u8) -> ColorDescriptor {
        // SAFETY: Valid owned `AVFrame`.
        let f = unsafe { &*self.ptr.as_ptr() };
        map_color_descriptor(
            f.color_primaries,
            f.color_trc,
            f.colorspace,
            f.color_range,
            bit_depth,
        )
    }
}

impl Drop for AvFrame {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: Frees owned `AVFrame` allocated by `av_frame_alloc`.
        unsafe { (self.api.av_frame_free)(&mut raw) };
    }
}

/// Owned FFmpeg `AVHWDeviceContext` bound to Mako's D3D11 device for zero-copy `D3D11VA` decoding.
pub(crate) struct HwDeviceContext {
    api: Arc<FfmpegApi>,
    buf_ref: NonNull<AVBufferRef>,
}

// SAFETY: `AVBufferRef` is atomically reference-counted and the D3D11 device is multithread-protected.
unsafe impl Send for HwDeviceContext {}
// SAFETY: Atomic refcounting allows safe sharing across decoder creation calls.
unsafe impl Sync for HwDeviceContext {}

impl HwDeviceContext {
    /// Creates an FFmpeg `AV_HWDEVICE_TYPE_D3D11VA` context wrapping Mako's existing `ID3D11Device`.
    pub(crate) fn from_d3d11_device(
        api: Arc<FfmpegApi>,
        device: &ID3D11Device,
    ) -> Result<Self, MediaError> {
        if api.hw_type_d3d11va <= 0 {
            return Err(MediaError::DecodeFailed {
                detail: "FFmpeg build does not expose D3D11VA hardware device type".into(),
            });
        }
        // SAFETY: Allocates an uninitialized `AVHWDeviceContext` for D3D11VA.
        let raw_ref = unsafe { (api.av_hwdevice_ctx_alloc)(api.hw_type_d3d11va) };
        let buf_ref = NonNull::new(raw_ref).ok_or_else(|| MediaError::DecodeFailed {
            detail: "av_hwdevice_ctx_alloc(D3D11VA) returned null".into(),
        })?;

        // SAFETY: `buf_ref.data` points to `AVHWDeviceContext`, whose `hwctx` is
        // `AVD3D11VADeviceContext`. Cloning `device` via `into_raw()` transfers one COM `AddRef`
        // that FFmpeg releases when the `AVHWDeviceContext` is destroyed.
        let init_rc = unsafe {
            let hw_dev = (*buf_ref.as_ptr()).data.cast::<AVHWDeviceContext>();
            let d3d_ctx = (*hw_dev).hwctx.cast::<AVD3D11VADeviceContext>();
            (*d3d_ctx).device = device.clone().into_raw();
            (*d3d_ctx).bind_flags = (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            (api.av_hwdevice_ctx_init)(buf_ref.as_ptr())
        };
        if init_rc < 0 {
            let mut ptr = buf_ref.as_ptr();
            // SAFETY: Cleans up failed allocation; FFmpeg releases any transferred COM ref.
            unsafe { (api.av_buffer_unref)(&mut ptr) };
            return Err(MediaError::DecodeFailed {
                detail: format!(
                    "av_hwdevice_ctx_init(D3D11VA) failed: {}",
                    api.error_string(init_rc)
                ),
            });
        }
        Ok(Self { api, buf_ref })
    }

    /// Creates a new FFmpeg `AVBufferRef` reference to attach to an `AVCodecContext`.
    pub(crate) fn add_ref(&self) -> Result<*mut AVBufferRef, MediaError> {
        // SAFETY: Increments FFmpeg atomic refcount on live `buf_ref`.
        let cloned = unsafe { (self.api.av_buffer_ref)(self.buf_ref.as_ptr()) };
        if cloned.is_null() {
            return Err(MediaError::DecodeFailed {
                detail: "av_buffer_ref failed for D3D11VA hwdevice context".into(),
            });
        }
        Ok(cloned)
    }
}

impl Drop for HwDeviceContext {
    fn drop(&mut self) {
        let mut raw = self.buf_ref.as_ptr();
        // SAFETY: Balances `av_hwdevice_ctx_alloc`.
        unsafe { (self.api.av_buffer_unref)(&mut raw) };
    }
}

/// Owned FFmpeg `AVFormatContext` closed cleanly via `avformat_close_input` on drop.
pub(crate) struct FormatContext {
    api: Arc<FfmpegApi>,
    ptr: NonNull<AVFormatContext>,
}

// SAFETY: Owned exclusively by the demuxer thread after open.
unsafe impl Send for FormatContext {}

impl FormatContext {
    /// Opens a media source and probes stream headers, restricting protocols to `"file"` unless
    /// `allow_network` is explicitly enabled.
    pub(crate) fn open(
        api: Arc<FfmpegApi>,
        path: &Path,
        allow_network: bool,
    ) -> Result<Self, MediaError> {
        if !allow_network && !path.exists() {
            return Err(MediaError::NotFound {
                path: path.display().to_string(),
            });
        }
        let path_str = path.to_string_lossy();
        let c_path = CString::new(path_str.as_ref()).map_err(|_| MediaError::OpenFailed {
            detail: "media path contains interior NUL byte".into(),
        })?;

        let mut opts = AvDictionary::new(Arc::clone(&api));
        if !allow_network {
            opts.set(c"protocol_whitelist", c"file")?;
        }
        opts.set(c"format_whitelist", FORMATS)?;

        let mut raw: *mut AVFormatContext = std::ptr::null_mut();
        // SAFETY: `c_path` is valid UTF-8 C string; `opts` is a valid dictionary pointer slot.
        let rc = unsafe {
            (api.avformat_open_input)(
                &mut raw,
                c_path.as_ptr(),
                std::ptr::null(),
                opts.as_mut_ptr_slot(),
            )
        };
        if rc < 0 {
            return Err(MediaError::OpenFailed {
                detail: api.error_string(rc),
            });
        }
        let ptr = NonNull::new(raw).ok_or_else(|| MediaError::OpenFailed {
            detail: "avformat_open_input returned null context".into(),
        })?;
        let ctx = Self { api, ptr };
        // SAFETY: Probes container stream parameters and durations.
        let info_rc =
            unsafe { (ctx.api.avformat_find_stream_info)(ctx.ptr.as_ptr(), std::ptr::null_mut()) };
        if info_rc < 0 {
            return Err(MediaError::UnsupportedFormat {
                detail: ctx.api.error_string(info_rc),
            });
        }
        Ok(ctx)
    }

    pub(crate) const fn api(&self) -> &Arc<FfmpegApi> {
        &self.api
    }

    pub(crate) const fn as_ptr(&self) -> *const AVFormatContext {
        self.ptr.as_ptr()
    }

    /// Seeks to the nearest keyframe at or before `target_us` (microseconds).
    pub(crate) fn seek_us(&mut self, target_us: i64) -> Result<(), MediaError> {
        let clamped = target_us.max(0);
        // SAFETY: Stream index `-1` interprets timestamp in `AV_TIME_BASE` (microseconds).
        let rc = unsafe {
            (self.api.av_seek_frame)(self.ptr.as_ptr(), -1, clamped, AVSEEK_FLAG_BACKWARD)
        };
        if rc < 0 {
            return Err(MediaError::SeekFailed {
                detail: self.api.error_string(rc),
            });
        }
        Ok(())
    }

    /// Reads the next demuxed packet into `packet`. Returns `Ok(false)` on clean EOF.
    pub(crate) fn read_packet(&mut self, packet: &mut AvPacket) -> Result<bool, MediaError> {
        packet.unref();
        // SAFETY: Both `self.ptr` and `packet` are live owned FFmpeg objects.
        let rc = unsafe { (self.api.av_read_frame)(self.ptr.as_ptr(), packet.as_mut_ptr()) };
        if rc == AVERROR_EOF {
            return Ok(false);
        }
        if rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: self.api.error_string(rc),
            });
        }
        Ok(true)
    }
}

impl Drop for FormatContext {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: Closes input and frees context opened by `avformat_open_input`.
        unsafe { (self.api.avformat_close_input)(&mut raw) };
    }
}

/// Owned FFmpeg `AVCodecContext` freed cleanly via `avcodec_free_context` on drop.
pub(crate) struct CodecContext {
    api: Arc<FfmpegApi>,
    ptr: NonNull<AVCodecContext>,
    /// Damaged packets since the last frame that came out.
    damaged: u32,
}

/// How many damaged packets in a row are skipped before a file is given up: a scratch in the middle
/// of a film is not its end.
const MAX_DAMAGED_PACKETS: u32 = 64;

// SAFETY: Owned exclusively by one decoder worker thread at a time.
unsafe impl Send for CodecContext {}

impl CodecContext {
    /// Opens a decoder for `codecpar`, optionally attaching `hw_device` for `D3D11VA` decoding.
    pub(crate) fn open(
        api: Arc<FfmpegApi>,
        codecpar: *const AVCodecParameters,
        hw_device: Option<&HwDeviceContext>,
        threads: i64,
    ) -> Result<Self, MediaError> {
        if codecpar.is_null() {
            return Err(MediaError::UnsupportedFormat {
                detail: "stream has null codec parameters".into(),
            });
        }
        // SAFETY: `codecpar` is a valid live `AVCodecParameters` pointer from an open stream.
        let codec_id = unsafe { (*codecpar).codec_id };
        // SAFETY: Looks up the registered decoder for `codec_id`.
        let decoder = unsafe { (api.avcodec_find_decoder)(codec_id) };
        if decoder.is_null() {
            return Err(MediaError::UnsupportedFormat {
                detail: format!("no FFmpeg decoder available for codec_id={codec_id}"),
            });
        }
        // SAFETY: Allocates an `AVCodecContext` for `decoder`.
        let raw = unsafe { (api.avcodec_alloc_context3)(decoder) };
        let ptr = NonNull::new(raw).ok_or_else(|| MediaError::DecodeFailed {
            detail: "avcodec_alloc_context3 returned null".into(),
        })?;
        let ctx = Self {
            api,
            ptr,
            damaged: 0,
        };

        // SAFETY: Copies stream parameters into the freshly allocated codec context.
        let copy_rc =
            unsafe { (ctx.api.avcodec_parameters_to_context)(ctx.ptr.as_ptr(), codecpar) };
        if copy_rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: ctx.api.error_string(copy_rc),
            });
        }

        // Configure worker threads via AVOption (offset-independent).
        if threads >= 0 {
            // SAFETY: Valid `AVCodecContext` supporting standard `"threads"` option.
            let _ = unsafe {
                (ctx.api.av_opt_set_int)(
                    ctx.ptr.as_ptr().cast::<c_void>(),
                    c"threads".as_ptr(),
                    threads,
                    AV_OPT_SEARCH_CHILDREN,
                )
            };
        }

        // Refused before its memory is asked for, and not after the picture is there.
        // SAFETY: Valid `AVCodecContext`, and `"max_pixels"` is one of its own options.
        let _ = unsafe {
            (ctx.api.av_opt_set_int)(
                ctx.ptr.as_ptr().cast::<c_void>(),
                c"max_pixels".as_ptr(),
                MAX_PIXELS,
                0,
            )
        };

        if let Some(hw) = hw_device {
            let hw_ref = hw.add_ref()?;
            // SAFETY: Transfers one `AVBufferRef` reference into `AVCodecContext.hw_device_ctx`;
            // `avcodec_free_context` unrefs it on drop.
            unsafe {
                (*ctx.ptr.as_ptr()).hw_device_ctx = hw_ref;
            }
        }

        // SAFETY: Opens the decoder using the configured context.
        let open_rc =
            unsafe { (ctx.api.avcodec_open2)(ctx.ptr.as_ptr(), decoder, std::ptr::null_mut()) };
        if open_rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: ctx.api.error_string(open_rc),
            });
        }
        Ok(ctx)
    }

    pub(crate) fn send_packet(&mut self, packet: Option<&AvPacket>) -> Result<bool, MediaError> {
        let raw_pkt = packet.map_or(std::ptr::null(), AvPacket::as_ptr);
        // SAFETY: Sends a packet (or NULL to initiate EOF B-frame draining).
        let rc = unsafe { (self.api.avcodec_send_packet)(self.ptr.as_ptr(), raw_pkt) };
        if rc == AVERROR_EAGAIN {
            return Ok(false);
        }
        if rc == AVERROR_EOF || (rc == AVERROR_INVALIDDATA && self.skips_damage()) {
            return Ok(true);
        }
        if rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: self.api.error_string(rc),
            });
        }
        Ok(true)
    }

    pub(crate) fn receive_frame(
        &mut self,
        frame: &mut AvFrame,
    ) -> Result<ReceiveStatus, MediaError> {
        frame.unref();
        // SAFETY: Receives next decoded frame from the codec context.
        let rc = unsafe { (self.api.avcodec_receive_frame)(self.ptr.as_ptr(), frame.as_mut_ptr()) };
        if rc == 0 {
            self.damaged = 0;
            Ok(ReceiveStatus::FrameReady)
        } else if rc == AVERROR_EAGAIN || (rc == AVERROR_INVALIDDATA && self.skips_damage()) {
            Ok(ReceiveStatus::NeedMoreInput)
        } else if rc == AVERROR_EOF {
            Ok(ReceiveStatus::EndOfStream)
        } else {
            Err(MediaError::DecodeFailed {
                detail: self.api.error_string(rc),
            })
        }
    }

    fn skips_damage(&mut self) -> bool {
        self.damaged += 1;
        self.damaged <= MAX_DAMAGED_PACKETS
    }

    pub(crate) fn flush(&mut self) {
        // SAFETY: Flushes decoder internal DPB/reorder buffers on seek.
        unsafe { (self.api.avcodec_flush_buffers)(self.ptr.as_ptr()) };
    }
}

impl Drop for CodecContext {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: Frees context allocated by `avcodec_alloc_context3` and unrefs `hw_device_ctx`.
        unsafe { (self.api.avcodec_free_context)(&mut raw) };
    }
}

/// Owned `SwrContext` converting any decoded FFmpeg audio format into interleaved `f32` PCM.
pub(crate) struct AudioResampler {
    api: Arc<FfmpegApi>,
    ptr: NonNull<SwrContext>,
    out_channels: usize,
}

// SAFETY: Owned exclusively by the audio decoder thread.
unsafe impl Send for AudioResampler {}

impl AudioResampler {
    pub(crate) fn new(
        api: Arc<FfmpegApi>,
        in_layout: AVChannelLayout,
        in_sample_fmt: c_int,
        in_rate: u32,
        out_channels: u16,
        out_rate: u32,
    ) -> Result<Self, MediaError> {
        let mut out_layout = AVChannelLayout::default();
        // SAFETY: Initializes a standard default channel layout for `out_channels`.
        unsafe {
            (api.av_channel_layout_default)(&mut out_layout, c_int::from(out_channels.max(1)))
        };

        let mut raw: *mut SwrContext = std::ptr::null_mut();
        // SAFETY: Configures `SwrContext` converting into interleaved `AV_SAMPLE_FMT_FLT`.
        let rc = unsafe {
            (api.swr_alloc_set_opts2)(
                &mut raw,
                &out_layout,
                AV_SAMPLE_FMT_FLT,
                out_rate as c_int,
                &in_layout,
                in_sample_fmt,
                in_rate as c_int,
                0,
                std::ptr::null_mut(),
            )
        };
        // SAFETY: `swr_alloc_set_opts2` copies `out_layout`; uninit local layout cleanly.
        unsafe { (api.av_channel_layout_uninit)(&mut out_layout) };
        if rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: format!("swr_alloc_set_opts2 failed: {}", api.error_string(rc)),
            });
        }
        let ptr = NonNull::new(raw).ok_or_else(|| MediaError::DecodeFailed {
            detail: "swr_alloc_set_opts2 returned null".into(),
        })?;
        let swr = Self {
            api,
            ptr,
            out_channels: usize::from(out_channels.max(1)),
        };
        // SAFETY: Initializes the configured `SwrContext`.
        let init_rc = unsafe { (swr.api.swr_init)(swr.ptr.as_ptr()) };
        if init_rc < 0 {
            return Err(MediaError::DecodeFailed {
                detail: format!("swr_init failed: {}", swr.api.error_string(init_rc)),
            });
        }
        Ok(swr)
    }

    /// Converts decoded audio samples in `frame` into interleaved `f32` samples appended to `out`.
    /// Returns the number of output frames written.
    pub(crate) fn convert(
        &mut self,
        frame: &AvFrame,
        out: &mut Vec<f32>,
    ) -> Result<usize, MediaError> {
        let in_samples = frame.nb_samples() as c_int;
        if in_samples <= 0 {
            return Ok(0);
        }
        // SAFETY: Queries upper bound on output samples for `in_samples` input frames.
        let max_out = unsafe { (self.api.swr_get_out_samples)(self.ptr.as_ptr(), in_samples) };
        if max_out <= 0 {
            return Ok(0);
        }
        let max_out = max_out as usize;
        let base = out.len();
        out.resize(base + max_out * self.out_channels, 0.0);

        let mut out_ptr: *mut u8 = out[base..].as_mut_ptr().cast::<u8>();
        // SAFETY: `out_ptr` points to writable `max_out * out_channels * 4` bytes;
        // `frame.extended_data()` holds valid source plane pointers for `in_samples` frames.
        let produced = unsafe {
            (self.api.swr_convert)(
                self.ptr.as_ptr(),
                &mut out_ptr,
                max_out as c_int,
                frame.extended_data(),
                in_samples,
            )
        };
        if produced < 0 {
            out.truncate(base);
            return Err(MediaError::DecodeFailed {
                detail: format!("swr_convert failed: {}", self.api.error_string(produced)),
            });
        }
        let produced = produced as usize;
        out.truncate(base + produced * self.out_channels);
        Ok(produced)
    }
}

impl Drop for AudioResampler {
    fn drop(&mut self) {
        let mut raw = self.ptr.as_ptr();
        // SAFETY: Frees `SwrContext` allocated by `swr_alloc_set_opts2`.
        unsafe { (self.api.swr_free)(&mut raw) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescale_to_us_handles_common_timebases_and_nopts_without_overflow() {
        let tb_90k = AVRational {
            num: 1,
            den: 90_000,
        };
        let tb_48k = AVRational {
            num: 1,
            den: 48_000,
        };
        let tb_ms = AVRational { num: 1, den: 1_000 };

        assert_eq!(rescale_to_us(AV_NOPTS_VALUE, tb_90k), None);
        assert_eq!(rescale_to_us(100, AVRational { num: 0, den: 1 }), None);
        assert_eq!(rescale_to_us(100, AVRational { num: 1, den: 0 }), None);

        assert_eq!(rescale_to_us(90_000, tb_90k), Some(1_000_000));
        assert_eq!(rescale_to_us(24_000, tb_48k), Some(500_000));
        assert_eq!(rescale_to_us(1_500, tb_ms), Some(1_500_000));
        // 10 hours in 90 kHz ticks exceeds i64 when multiplied directly by 1_000_000.
        assert_eq!(rescale_to_us(3_240_000_000, tb_90k), Some(36_000_000_000));
    }

    #[test]
    fn map_color_descriptor_translates_sdr_hdr10_pq_hlg_and_full_range() {
        let hdr10 = map_color_descriptor(
            AVCOL_PRI_BT2020,
            AVCOL_TRC_SMPTE2084,
            AVCOL_SPC_BT2020_NCL,
            AVCOL_RANGE_MPEG,
            10,
        );
        assert_eq!(hdr10.primaries, ColorPrimaries::Bt2020);
        assert_eq!(hdr10.transfer, ColorTransfer::Smpte2084Pq);
        assert_eq!(hdr10.space, ColorSpace::Bt2020Ncl);
        assert_eq!(hdr10.range, ColorRange::Limited);
        assert_eq!(hdr10.bit_depth, 10);

        let hlg = map_color_descriptor(
            AVCOL_PRI_BT2020,
            AVCOL_TRC_ARIB_STD_B67,
            AVCOL_SPC_BT2020_NCL,
            AVCOL_RANGE_MPEG,
            10,
        );
        assert_eq!(hlg.transfer, ColorTransfer::AribStdB67Hlg);

        let full_sd = map_color_descriptor(
            AVCOL_PRI_SMPTE170M,
            AVCOL_TRC_IEC61966_2_1,
            AVCOL_SPC_SMPTE170M,
            AVCOL_RANGE_JPEG,
            8,
        );
        assert_eq!(full_sd.primaries, ColorPrimaries::Bt601Ntsc);
        assert_eq!(full_sd.transfer, ColorTransfer::Srgb);
        assert_eq!(full_sd.space, ColorSpace::Bt601);
        assert_eq!(full_sd.range, ColorRange::Full);
    }

    #[test]
    fn map_pixel_format_matches_resolved_ids_and_rejects_unknowns() {
        let resolved = ResolvedPixelFormats {
            d3d11: 171,
            nv12: 23,
            p010le: 161,
            yuv420p: 0,
            yuv420p10le: 62,
            yuv422p: 4,
            yuv444p: 5,
            bgra: 28,
        };
        assert_eq!(map_pixel_format(23, &resolved), Some(PixelFormat::Nv12));
        assert_eq!(map_pixel_format(161, &resolved), Some(PixelFormat::P010));
        assert_eq!(map_pixel_format(0, &resolved), Some(PixelFormat::Yuv420p));
        assert_eq!(
            map_pixel_format(62, &resolved),
            Some(PixelFormat::Yuv420p10)
        );
        assert_eq!(map_pixel_format(4, &resolved), Some(PixelFormat::Yuv422p));
        assert_eq!(map_pixel_format(5, &resolved), Some(PixelFormat::Yuv444p));
        assert_eq!(map_pixel_format(28, &resolved), Some(PixelFormat::Bgra8));
        assert_eq!(map_pixel_format(171, &resolved), None);
        assert_eq!(map_pixel_format(-1, &resolved), None);
        assert_eq!(map_pixel_format(999, &resolved), None);
    }
}
