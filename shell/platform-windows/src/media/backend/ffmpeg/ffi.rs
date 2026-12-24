//! Minimal, ABI-verified C-FFI bindings for FFmpeg 8.x shared libraries on Windows x64.
//!
//! Every struct layout and constant below matches the official FFmpeg `n8.1` public headers:
//! - `avutil-60.dll` (`LIBAVUTIL_VERSION_MAJOR == 60`)
//! - `swresample-6.dll` (`LIBSWRESAMPLE_VERSION_MAJOR == 6`)
//! - `avcodec-62.dll` (`LIBAVCODEC_VERSION_MAJOR == 62`)
//! - `avformat-62.dll` (`LIBAVFORMAT_VERSION_MAJOR == 62`)
//!
//! Pixel format and hardware device enum values are resolved dynamically at runtime via
//! `av_get_pix_fmt` and `av_hwdevice_find_type_by_name` to remain immune to enum additions.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use media_core::MediaError;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR};

use crate::tracker::to_wide_null;

/// Expected FFmpeg 8.x library major ABI versions.
pub(crate) const EXPECTED_AVUTIL_MAJOR: u32 = 60;
pub(crate) const EXPECTED_SWRESAMPLE_MAJOR: u32 = 6;
pub(crate) const EXPECTED_AVCODEC_MAJOR: u32 = 62;
pub(crate) const EXPECTED_AVFORMAT_MAJOR: u32 = 62;

pub(crate) const AVUTIL_DLL: &str = "avutil-60.dll";
pub(crate) const SWRESAMPLE_DLL: &str = "swresample-6.dll";
pub(crate) const AVCODEC_DLL: &str = "avcodec-62.dll";
pub(crate) const AVFORMAT_DLL: &str = "avformat-62.dll";

/// Sentinel indicating an unset timestamp in FFmpeg (`INT64_MIN`).
pub(crate) const AV_NOPTS_VALUE: i64 = i64::MIN;
/// FFmpeg's internal time base (`1_000_000` ticks per second = microseconds).
pub(crate) const AV_TIME_BASE: i64 = 1_000_000;
/// `AV_NUM_DATA_POINTERS` from `libavutil/frame.h`.
pub(crate) const AV_NUM_DATA_POINTERS: usize = 8;

// `AVMediaType` constants (`libavutil/avutil.h`).
pub(crate) const AVMEDIA_TYPE_VIDEO: c_int = 0;
pub(crate) const AVMEDIA_TYPE_AUDIO: c_int = 1;
pub(crate) const AVMEDIA_TYPE_SUBTITLE: c_int = 3;

// `AVSampleFormat` constants (`libavutil/samplefmt.h`).
pub(crate) const AV_SAMPLE_FMT_NONE: c_int = -1;
pub(crate) const AV_SAMPLE_FMT_FLT: c_int = 3;

// `AV_DISPOSITION_*` constants (`libavformat/avformat.h`).
pub(crate) const AV_DISPOSITION_DEFAULT: c_int = 1 << 0;
pub(crate) const AV_DISPOSITION_FORCED: c_int = 1 << 6;
pub(crate) const AV_DISPOSITION_ATTACHED_PIC: c_int = 1 << 10;

// `AVSEEK_FLAG_*` constants (`libavformat/avformat.h`).
pub(crate) const AVSEEK_FLAG_BACKWARD: c_int = 1;

// `AV_PKT_FLAG_*` constants (`libavcodec/packet.h`).
pub(crate) const AV_PKT_FLAG_KEY: c_int = 0x0001;

// `AV_DICT_*` constants (`libavutil/dict.h`).
pub(crate) const AV_DICT_IGNORE_SUFFIX: c_int = 2;

// `AV_OPT_SEARCH_CHILDREN` (`libavutil/opt.h`).
pub(crate) const AV_OPT_SEARCH_CHILDREN: c_int = 1 << 0;

// Standard `AVERROR` codes on Windows MSVC (`EAGAIN == 11` in UCRT `<errno.h>`).
pub(crate) const AVERROR_EAGAIN: c_int = -11;
/// `FFERRTAG('E', 'O', 'F', ' ')` = `-MKTAG('E', 'O', 'F', ' ')`.
pub(crate) const AVERROR_EOF: c_int = -(0x45 | (0x4F << 8) | (0x46 << 16) | (0x20 << 24));

// `AVColorRange` (`libavutil/pixfmt.h`).
pub(crate) const AVCOL_RANGE_UNSPECIFIED: c_int = 0;
pub(crate) const AVCOL_RANGE_MPEG: c_int = 1;
pub(crate) const AVCOL_RANGE_JPEG: c_int = 2;

// `AVColorPrimaries` (`libavutil/pixfmt.h`).
pub(crate) const AVCOL_PRI_BT709: c_int = 1;
pub(crate) const AVCOL_PRI_BT470BG: c_int = 5;
pub(crate) const AVCOL_PRI_SMPTE170M: c_int = 6;
pub(crate) const AVCOL_PRI_BT2020: c_int = 9;
pub(crate) const AVCOL_PRI_SMPTE432: c_int = 12;

// `AVColorTransferCharacteristic` (`libavutil/pixfmt.h`).
pub(crate) const AVCOL_TRC_BT709: c_int = 1;
pub(crate) const AVCOL_TRC_SMPTE170M: c_int = 6;
pub(crate) const AVCOL_TRC_LINEAR: c_int = 8;
pub(crate) const AVCOL_TRC_IEC61966_2_1: c_int = 13;
pub(crate) const AVCOL_TRC_BT2020_10: c_int = 14;
pub(crate) const AVCOL_TRC_BT2020_12: c_int = 15;
pub(crate) const AVCOL_TRC_SMPTE2084: c_int = 16;
pub(crate) const AVCOL_TRC_ARIB_STD_B67: c_int = 18;

// `AVColorSpace` (`libavutil/pixfmt.h`).
pub(crate) const AVCOL_SPC_RGB: c_int = 0;
pub(crate) const AVCOL_SPC_BT709: c_int = 1;
pub(crate) const AVCOL_SPC_BT470BG: c_int = 5;
pub(crate) const AVCOL_SPC_SMPTE170M: c_int = 6;
pub(crate) const AVCOL_SPC_BT2020_NCL: c_int = 9;

// Opaque C structs accessed strictly via pointers.
#[repr(C)]
pub(crate) struct AVClass {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct AVDictionary {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct AVCodec {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct AVInputFormat {
    pub name: *const c_char,
    pub long_name: *const c_char,
}
#[repr(C)]
pub(crate) struct AVIOContext {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct SwrContext {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AVRational {
    pub num: c_int,
    pub den: c_int,
}

#[repr(C)]
pub(crate) struct AVDictionaryEntry {
    pub key: *mut c_char,
    pub value: *mut c_char,
}

#[repr(C)]
pub(crate) struct AVBufferRef {
    pub buffer: *mut c_void,
    pub data: *mut u8,
    pub size: usize,
}

/// Exact `AVChannelLayout` layout from FFmpeg `n8.1` (`libavutil/channel_layout.h`).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct AVChannelLayout {
    pub order: c_int,
    pub nb_channels: c_int,
    pub u_mask: u64,
    pub opaque: *mut c_void,
}

impl Default for AVChannelLayout {
    fn default() -> Self {
        Self {
            order: 0,
            nb_channels: 0,
            u_mask: 0,
            opaque: std::ptr::null_mut(),
        }
    }
}

/// Exact `AVHWDeviceContext` prefix from FFmpeg `n8.1` (`libavutil/hwcontext.h`).
#[repr(C)]
pub(crate) struct AVHWDeviceContext {
    pub av_class: *const AVClass,
    pub hw_type: c_int,
    pub hwctx: *mut c_void,
    pub free: Option<unsafe extern "C" fn(*mut AVHWDeviceContext)>,
    pub user_opaque: *mut c_void,
}

/// Exact `AVD3D11VADeviceContext` layout from FFmpeg `n8.1` (`libavutil/hwcontext_d3d11va.h`).
#[repr(C)]
pub(crate) struct AVD3D11VADeviceContext {
    pub device: *mut c_void,
    pub device_context: *mut c_void,
    pub video_device: *mut c_void,
    pub video_context: *mut c_void,
    pub lock: Option<unsafe extern "C" fn(*mut c_void)>,
    pub unlock: Option<unsafe extern "C" fn(*mut c_void)>,
    pub lock_ctx: *mut c_void,
    pub bind_flags: u32,
    pub misc_flags: u32,
}

/// Exact `AVPacket` prefix from FFmpeg `n8.1` (`libavcodec/packet.h`).
#[repr(C)]
pub(crate) struct AVPacket {
    pub buf: *mut AVBufferRef,
    pub pts: i64,
    pub dts: i64,
    pub data: *mut u8,
    pub size: c_int,
    pub stream_index: c_int,
    pub flags: c_int,
    pub side_data: *mut c_void,
    pub side_data_elems: c_int,
    pub duration: i64,
    pub pos: i64,
    pub opaque: *mut c_void,
    pub opaque_ref: *mut AVBufferRef,
    pub time_base: AVRational,
}

/// Exact `AVCodecParameters` layout from FFmpeg `n8.1` (`libavcodec/codec_par.h`).
#[repr(C)]
pub(crate) struct AVCodecParameters {
    pub codec_type: c_int,
    pub codec_id: c_int,
    pub codec_tag: u32,
    pub extradata: *mut u8,
    pub extradata_size: c_int,
    pub coded_side_data: *mut c_void,
    pub nb_coded_side_data: c_int,
    pub format: c_int,
    pub bit_rate: i64,
    pub bits_per_coded_sample: c_int,
    pub bits_per_raw_sample: c_int,
    pub profile: c_int,
    pub level: c_int,
    pub width: c_int,
    pub height: c_int,
    pub sample_aspect_ratio: AVRational,
    pub framerate: AVRational,
    pub field_order: c_int,
    pub color_range: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub color_space: c_int,
    pub chroma_location: c_int,
    pub video_delay: c_int,
    pub ch_layout: AVChannelLayout,
    pub sample_rate: c_int,
    pub block_align: c_int,
    pub frame_size: c_int,
    pub initial_padding: c_int,
    pub trailing_padding: c_int,
    pub seek_preroll: c_int,
    pub alpha_mode: c_int,
}

/// Exact `AVStream` prefix from FFmpeg `n8.1` (`libavformat/avformat.h`).
#[repr(C)]
pub(crate) struct AVStream {
    pub av_class: *const AVClass,
    pub index: c_int,
    pub id: c_int,
    pub codecpar: *mut AVCodecParameters,
    pub priv_data: *mut c_void,
    pub time_base: AVRational,
    pub start_time: i64,
    pub duration: i64,
    pub nb_frames: i64,
    pub disposition: c_int,
    pub discard: c_int,
    pub sample_aspect_ratio: AVRational,
    pub metadata: *mut AVDictionary,
    pub avg_frame_rate: AVRational,
    pub attached_pic: AVPacket,
    pub event_flags: c_int,
    pub r_frame_rate: AVRational,
    pub pts_wrap_bits: c_int,
}

/// Exact `AVChapter` layout from FFmpeg `n8.1` (`libavformat/avformat.h`).
#[repr(C)]
pub(crate) struct AVChapter {
    pub id: i64,
    pub time_base: AVRational,
    pub start: i64,
    pub end: i64,
    pub metadata: *mut AVDictionary,
}

/// Exact `AVFormatContext` prefix up to `metadata` from FFmpeg `n8.1` (`libavformat/avformat.h`).
#[repr(C)]
pub(crate) struct AVFormatContext {
    pub av_class: *const AVClass,
    pub iformat: *const AVInputFormat,
    pub oformat: *const c_void,
    pub priv_data: *mut c_void,
    pub pb: *mut AVIOContext,
    pub ctx_flags: c_int,
    pub nb_streams: c_uint,
    pub streams: *mut *mut AVStream,
    pub nb_stream_groups: c_uint,
    pub stream_groups: *mut *mut c_void,
    pub nb_chapters: c_uint,
    pub chapters: *mut *mut AVChapter,
    pub url: *mut c_char,
    pub start_time: i64,
    pub duration: i64,
    pub bit_rate: i64,
    pub packet_size: c_uint,
    pub max_delay: c_int,
    pub flags: c_int,
    pub probesize: i64,
    pub max_analyze_duration: i64,
    pub key: *const u8,
    pub keylen: c_int,
    pub nb_programs: c_uint,
    pub programs: *mut *mut c_void,
    pub video_codec_id: c_int,
    pub audio_codec_id: c_int,
    pub subtitle_codec_id: c_int,
    pub data_codec_id: c_int,
    pub metadata: *mut AVDictionary,
}

/// Exact `AVFrame` layout from FFmpeg `n8.1` (`libavutil/frame.h`).
#[repr(C)]
pub(crate) struct AVFrame {
    pub data: [*mut u8; AV_NUM_DATA_POINTERS],
    pub linesize: [c_int; AV_NUM_DATA_POINTERS],
    pub extended_data: *mut *mut u8,
    pub width: c_int,
    pub height: c_int,
    pub nb_samples: c_int,
    pub format: c_int,
    pub pict_type: c_int,
    pub sample_aspect_ratio: AVRational,
    pub pts: i64,
    pub pkt_dts: i64,
    pub time_base: AVRational,
    pub quality: c_int,
    pub opaque: *mut c_void,
    pub repeat_pict: c_int,
    pub sample_rate: c_int,
    pub buf: [*mut AVBufferRef; AV_NUM_DATA_POINTERS],
    pub extended_buf: *mut *mut AVBufferRef,
    pub nb_extended_buf: c_int,
    pub side_data: *mut *mut c_void,
    pub nb_side_data: c_int,
    pub flags: c_int,
    pub color_range: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub colorspace: c_int,
    pub chroma_location: c_int,
    pub best_effort_timestamp: i64,
    pub metadata: *mut AVDictionary,
    pub decode_error_flags: c_int,
    pub hw_frames_ctx: *mut AVBufferRef,
    pub opaque_ref: *mut AVBufferRef,
    pub crop_top: usize,
    pub crop_bottom: usize,
    pub crop_left: usize,
    pub crop_right: usize,
    pub private_ref: *mut c_void,
    pub ch_layout: AVChannelLayout,
    pub duration: i64,
    pub alpha_mode: c_int,
}

/// Exact `AVCodecContext` prefix up to `hw_device_ctx` from FFmpeg `n8.1` (`libavcodec/avcodec.h`).
#[repr(C)]
pub(crate) struct AVCodecContext {
    pub av_class: *const AVClass,
    pub log_level_offset: c_int,
    pub codec_type: c_int,
    pub codec: *const AVCodec,
    pub codec_id: c_int,
    pub codec_tag: c_uint,
    pub priv_data: *mut c_void,
    pub internal: *mut c_void,
    pub opaque: *mut c_void,
    pub bit_rate: i64,
    pub flags: c_int,
    pub flags2: c_int,
    pub extradata: *mut u8,
    pub extradata_size: c_int,
    pub time_base: AVRational,
    pub pkt_timebase: AVRational,
    pub framerate: AVRational,
    pub delay: c_int,
    pub width: c_int,
    pub height: c_int,
    pub coded_width: c_int,
    pub coded_height: c_int,
    pub sample_aspect_ratio: AVRational,
    pub pix_fmt: c_int,
    pub sw_pix_fmt: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub colorspace: c_int,
    pub color_range: c_int,
    pub chroma_sample_location: c_int,
    pub field_order: c_int,
    pub refs: c_int,
    pub has_b_frames: c_int,
    pub slice_flags: c_int,
    pub draw_horiz_band: Option<unsafe extern "C" fn()>,
    pub get_format: Option<unsafe extern "C" fn(*mut AVCodecContext, *const c_int) -> c_int>,
    pub max_b_frames: c_int,
    pub b_quant_factor: f32,
    pub b_quant_offset: f32,
    pub i_quant_factor: f32,
    pub i_quant_offset: f32,
    pub lumi_masking: f32,
    pub temporal_cplx_masking: f32,
    pub spatial_cplx_masking: f32,
    pub p_masking: f32,
    pub dark_masking: f32,
    pub nsse_weight: c_int,
    pub me_cmp: c_int,
    pub me_sub_cmp: c_int,
    pub mb_cmp: c_int,
    pub ildct_cmp: c_int,
    pub dia_size: c_int,
    pub last_predictor_count: c_int,
    pub me_pre_cmp: c_int,
    pub pre_dia_size: c_int,
    pub me_subpel_quality: c_int,
    pub me_range: c_int,
    pub mb_decision: c_int,
    pub intra_matrix: *mut u16,
    pub inter_matrix: *mut u16,
    pub chroma_intra_matrix: *mut u16,
    pub intra_dc_precision: c_int,
    pub mb_lmin: c_int,
    pub mb_lmax: c_int,
    pub bidir_refine: c_int,
    pub keyint_min: c_int,
    pub gop_size: c_int,
    pub mv0_threshold: c_int,
    pub slices: c_int,
    pub sample_rate: c_int,
    pub sample_fmt: c_int,
    pub ch_layout: AVChannelLayout,
    pub frame_size: c_int,
    pub block_align: c_int,
    pub cutoff: c_int,
    pub audio_service_type: c_int,
    pub request_sample_fmt: c_int,
    pub initial_padding: c_int,
    pub trailing_padding: c_int,
    pub seek_preroll: c_int,
    pub get_buffer2: Option<unsafe extern "C" fn()>,
    pub bit_rate_tolerance: c_int,
    pub global_quality: c_int,
    pub compression_level: c_int,
    pub qcompress: f32,
    pub qblur: f32,
    pub qmin: c_int,
    pub qmax: c_int,
    pub max_qdiff: c_int,
    pub rc_buffer_size: c_int,
    pub rc_override_count: c_int,
    pub rc_override: *mut c_void,
    pub rc_max_rate: i64,
    pub rc_min_rate: i64,
    pub rc_max_available_vbv_use: f32,
    pub rc_min_vbv_overflow_use: f32,
    pub rc_initial_buffer_occupancy: c_int,
    pub trellis: c_int,
    pub stats_out: *mut c_char,
    pub stats_in: *mut c_char,
    pub workaround_bugs: c_int,
    pub strict_std_compliance: c_int,
    pub error_concealment: c_int,
    pub debug: c_int,
    pub err_recognition: c_int,
    pub hwaccel: *const c_void,
    pub hwaccel_context: *mut c_void,
    pub hw_frames_ctx: *mut AVBufferRef,
    pub hw_device_ctx: *mut AVBufferRef,
}

/// Runtime-resolved `AVPixelFormat` IDs queried from `av_get_pix_fmt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResolvedPixelFormats {
    pub d3d11: c_int,
    pub nv12: c_int,
    pub p010le: c_int,
    pub yuv420p: c_int,
    pub yuv420p10le: c_int,
    pub yuv422p: c_int,
    pub yuv444p: c_int,
    pub bgra: c_int,
}

/// Owned Windows DLL handle freed on drop.
struct OwnedModule(HMODULE);

// SAFETY: Windows `HMODULE` handles are process-global read-only module descriptors.
unsafe impl Send for OwnedModule {}
// SAFETY: Process-global DLL module handles are thread-safe for `GetProcAddress`.
unsafe impl Sync for OwnedModule {}

impl Drop for OwnedModule {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Module handle was loaded by `LoadLibraryW` and owned by `OwnedModule`.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

/// Dynamically loaded FFmpeg 8.x function-pointer table shared across decoder instances.
pub(crate) struct FfmpegApi {
    // Drop order: unload dependent modules in reverse dependency order.
    _avformat: OwnedModule,
    _avcodec: OwnedModule,
    _swresample: OwnedModule,
    _avutil: OwnedModule,

    pub pix_fmts: ResolvedPixelFormats,
    pub hw_type_d3d11va: c_int,

    // libavutil
    pub avutil_version: unsafe extern "C" fn() -> c_uint,
    pub av_frame_alloc: unsafe extern "C" fn() -> *mut AVFrame,
    pub av_frame_free: unsafe extern "C" fn(*mut *mut AVFrame),
    pub av_frame_unref: unsafe extern "C" fn(*mut AVFrame),
    pub av_dict_set:
        unsafe extern "C" fn(*mut *mut AVDictionary, *const c_char, *const c_char, c_int) -> c_int,
    pub av_dict_get: unsafe extern "C" fn(
        *const AVDictionary,
        *const c_char,
        *const AVDictionaryEntry,
        c_int,
    ) -> *mut AVDictionaryEntry,
    pub av_dict_free: unsafe extern "C" fn(*mut *mut AVDictionary),
    pub av_get_pix_fmt: unsafe extern "C" fn(*const c_char) -> c_int,
    pub av_hwdevice_find_type_by_name: unsafe extern "C" fn(*const c_char) -> c_int,
    pub av_hwdevice_ctx_alloc: unsafe extern "C" fn(c_int) -> *mut AVBufferRef,
    pub av_hwdevice_ctx_init: unsafe extern "C" fn(*mut AVBufferRef) -> c_int,
    pub av_buffer_ref: unsafe extern "C" fn(*mut AVBufferRef) -> *mut AVBufferRef,
    pub av_buffer_unref: unsafe extern "C" fn(*mut *mut AVBufferRef),
    pub av_opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    pub av_channel_layout_default: unsafe extern "C" fn(*mut AVChannelLayout, c_int),
    pub av_channel_layout_uninit: unsafe extern "C" fn(*mut AVChannelLayout),
    pub av_strerror: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,

    // libswresample
    pub swresample_version: unsafe extern "C" fn() -> c_uint,
    pub swr_alloc_set_opts2: unsafe extern "C" fn(
        *mut *mut SwrContext,
        *const AVChannelLayout,
        c_int,
        c_int,
        *const AVChannelLayout,
        c_int,
        c_int,
        c_int,
        *mut c_void,
    ) -> c_int,
    pub swr_init: unsafe extern "C" fn(*mut SwrContext) -> c_int,
    pub swr_convert: unsafe extern "C" fn(
        *mut SwrContext,
        *mut *mut u8,
        c_int,
        *const *const u8,
        c_int,
    ) -> c_int,
    pub swr_get_out_samples: unsafe extern "C" fn(*mut SwrContext, c_int) -> c_int,
    pub swr_free: unsafe extern "C" fn(*mut *mut SwrContext),

    // libavcodec
    pub avcodec_version: unsafe extern "C" fn() -> c_uint,
    pub avcodec_find_decoder: unsafe extern "C" fn(c_int) -> *const AVCodec,
    pub avcodec_get_name: unsafe extern "C" fn(c_int) -> *const c_char,
    pub avcodec_alloc_context3: unsafe extern "C" fn(*const AVCodec) -> *mut AVCodecContext,
    pub avcodec_free_context: unsafe extern "C" fn(*mut *mut AVCodecContext),
    pub avcodec_parameters_to_context:
        unsafe extern "C" fn(*mut AVCodecContext, *const AVCodecParameters) -> c_int,
    pub avcodec_open2:
        unsafe extern "C" fn(*mut AVCodecContext, *const AVCodec, *mut *mut AVDictionary) -> c_int,
    pub avcodec_send_packet: unsafe extern "C" fn(*mut AVCodecContext, *const AVPacket) -> c_int,
    pub avcodec_receive_frame: unsafe extern "C" fn(*mut AVCodecContext, *mut AVFrame) -> c_int,
    pub avcodec_flush_buffers: unsafe extern "C" fn(*mut AVCodecContext),
    pub av_packet_alloc: unsafe extern "C" fn() -> *mut AVPacket,
    pub av_packet_free: unsafe extern "C" fn(*mut *mut AVPacket),
    pub av_packet_unref: unsafe extern "C" fn(*mut AVPacket),
    pub av_packet_ref: unsafe extern "C" fn(*mut AVPacket, *const AVPacket) -> c_int,

    // libavformat
    pub avformat_version: unsafe extern "C" fn() -> c_uint,
    pub avformat_open_input: unsafe extern "C" fn(
        *mut *mut AVFormatContext,
        *const c_char,
        *const AVInputFormat,
        *mut *mut AVDictionary,
    ) -> c_int,
    pub avformat_close_input: unsafe extern "C" fn(*mut *mut AVFormatContext),
    pub avformat_find_stream_info:
        unsafe extern "C" fn(*mut AVFormatContext, *mut *mut AVDictionary) -> c_int,
    pub av_read_frame: unsafe extern "C" fn(*mut AVFormatContext, *mut AVPacket) -> c_int,
    pub av_seek_frame: unsafe extern "C" fn(*mut AVFormatContext, c_int, i64, c_int) -> c_int,
}

static FFMPEG_API: OnceLock<Result<Arc<FfmpegApi>, String>> = OnceLock::new();

impl FfmpegApi {
    /// Returns the process-wide dynamically loaded FFmpeg 8.x API table, loading DLLs on first use.
    pub(crate) fn load() -> Result<Arc<Self>, MediaError> {
        FFMPEG_API
            .get_or_init(|| Self::load_uncached().map(Arc::new))
            .clone()
            .map_err(|detail| MediaError::OpenFailed { detail })
    }

    /// Formats an FFmpeg negative error code using `av_strerror`.
    pub(crate) fn error_string(&self, errnum: c_int) -> String {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is valid writable storage of length 256.
        let rc = unsafe { (self.av_strerror)(errnum, buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0
            && let Ok(cstr) = CStr::from_bytes_until_nul(&buf)
        {
            return cstr.to_string_lossy().into_owned();
        }
        format!("FFmpeg error code {errnum}")
    }

    fn load_uncached() -> Result<Self, String> {
        let search_dirs = candidate_dll_dirs();
        let avutil = load_dll(&search_dirs, AVUTIL_DLL)?;
        let swresample = load_dll(&search_dirs, SWRESAMPLE_DLL)?;
        let avcodec = load_dll(&search_dirs, AVCODEC_DLL)?;
        let avformat = load_dll(&search_dirs, AVFORMAT_DLL)?;

        macro_rules! sym {
            ($module:expr, $name:literal) => {
                // SAFETY: Caller specifies the exact C ABI function signature matching FFmpeg n8.1.
                unsafe { load_symbol($module.0, concat!($name, "\0"))? }
            };
        }

        let avutil_version: unsafe extern "C" fn() -> c_uint = sym!(&avutil, "avutil_version");
        let swresample_version: unsafe extern "C" fn() -> c_uint =
            sym!(&swresample, "swresample_version");
        let avcodec_version: unsafe extern "C" fn() -> c_uint = sym!(&avcodec, "avcodec_version");
        let avformat_version: unsafe extern "C" fn() -> c_uint =
            sym!(&avformat, "avformat_version");

        // Verify exact FFmpeg 8.x major ABI versions before dereferencing any struct!
        // SAFETY: Zero-argument version query functions returning packed `(major << 16) | ...`.
        unsafe {
            verify_major("avutil", avutil_version(), EXPECTED_AVUTIL_MAJOR)?;
            verify_major(
                "swresample",
                swresample_version(),
                EXPECTED_SWRESAMPLE_MAJOR,
            )?;
            verify_major("avcodec", avcodec_version(), EXPECTED_AVCODEC_MAJOR)?;
            verify_major("avformat", avformat_version(), EXPECTED_AVFORMAT_MAJOR)?;
        }

        let av_get_pix_fmt: unsafe extern "C" fn(*const c_char) -> c_int =
            sym!(&avutil, "av_get_pix_fmt");
        let av_hwdevice_find_type_by_name: unsafe extern "C" fn(*const c_char) -> c_int =
            sym!(&avutil, "av_hwdevice_find_type_by_name");

        let query_pix_fmt = |name: &'static CStr| -> c_int {
            // SAFETY: Static NUL-terminated ASCII pixel format name.
            unsafe { av_get_pix_fmt(name.as_ptr()) }
        };
        let pix_fmts = ResolvedPixelFormats {
            d3d11: query_pix_fmt(c"d3d11"),
            nv12: query_pix_fmt(c"nv12"),
            p010le: query_pix_fmt(c"p010le"),
            yuv420p: query_pix_fmt(c"yuv420p"),
            yuv420p10le: query_pix_fmt(c"yuv420p10le"),
            yuv422p: query_pix_fmt(c"yuv422p"),
            yuv444p: query_pix_fmt(c"yuv444p"),
            bgra: query_pix_fmt(c"bgra"),
        };
        // SAFETY: Static NUL-terminated ASCII hwdevice name.
        let hw_type_d3d11va = unsafe { av_hwdevice_find_type_by_name(c"d3d11va".as_ptr()) };

        Ok(Self {
            pix_fmts,
            hw_type_d3d11va,
            avutil_version,
            av_frame_alloc: sym!(&avutil, "av_frame_alloc"),
            av_frame_free: sym!(&avutil, "av_frame_free"),
            av_frame_unref: sym!(&avutil, "av_frame_unref"),
            av_dict_set: sym!(&avutil, "av_dict_set"),
            av_dict_get: sym!(&avutil, "av_dict_get"),
            av_dict_free: sym!(&avutil, "av_dict_free"),
            av_get_pix_fmt,
            av_hwdevice_find_type_by_name,
            av_hwdevice_ctx_alloc: sym!(&avutil, "av_hwdevice_ctx_alloc"),
            av_hwdevice_ctx_init: sym!(&avutil, "av_hwdevice_ctx_init"),
            av_buffer_ref: sym!(&avutil, "av_buffer_ref"),
            av_buffer_unref: sym!(&avutil, "av_buffer_unref"),
            av_opt_set_int: sym!(&avutil, "av_opt_set_int"),
            av_channel_layout_default: sym!(&avutil, "av_channel_layout_default"),
            av_channel_layout_uninit: sym!(&avutil, "av_channel_layout_uninit"),
            av_strerror: sym!(&avutil, "av_strerror"),
            swresample_version,
            swr_alloc_set_opts2: sym!(&swresample, "swr_alloc_set_opts2"),
            swr_init: sym!(&swresample, "swr_init"),
            swr_convert: sym!(&swresample, "swr_convert"),
            swr_get_out_samples: sym!(&swresample, "swr_get_out_samples"),
            swr_free: sym!(&swresample, "swr_free"),
            avcodec_version,
            avcodec_find_decoder: sym!(&avcodec, "avcodec_find_decoder"),
            avcodec_get_name: sym!(&avcodec, "avcodec_get_name"),
            avcodec_alloc_context3: sym!(&avcodec, "avcodec_alloc_context3"),
            avcodec_free_context: sym!(&avcodec, "avcodec_free_context"),
            avcodec_parameters_to_context: sym!(&avcodec, "avcodec_parameters_to_context"),
            avcodec_open2: sym!(&avcodec, "avcodec_open2"),
            avcodec_send_packet: sym!(&avcodec, "avcodec_send_packet"),
            avcodec_receive_frame: sym!(&avcodec, "avcodec_receive_frame"),
            avcodec_flush_buffers: sym!(&avcodec, "avcodec_flush_buffers"),
            av_packet_alloc: sym!(&avcodec, "av_packet_alloc"),
            av_packet_free: sym!(&avcodec, "av_packet_free"),
            av_packet_unref: sym!(&avcodec, "av_packet_unref"),
            av_packet_ref: sym!(&avcodec, "av_packet_ref"),
            avformat_version,
            avformat_open_input: sym!(&avformat, "avformat_open_input"),
            avformat_close_input: sym!(&avformat, "avformat_close_input"),
            avformat_find_stream_info: sym!(&avformat, "avformat_find_stream_info"),
            av_read_frame: sym!(&avformat, "av_read_frame"),
            av_seek_frame: sym!(&avformat, "av_seek_frame"),
            _avformat: avformat,
            _avcodec: avcodec,
            _swresample: swresample,
            _avutil: avutil,
        })
    }
}

fn verify_major(name: &str, version_int: u32, expected: u32) -> Result<(), String> {
    let major = version_int >> 16;
    if major != expected {
        return Err(format!(
            "FFmpeg {name} ABI major mismatch: expected {expected}, found {major}"
        ));
    }
    Ok(())
}

fn candidate_dll_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.to_path_buf());
    }
    if let Ok(custom) = std::env::var("MAKO_FFMPEG_DIR") {
        let p = PathBuf::from(custom.trim());
        if !p.as_os_str().is_empty() {
            dirs.push(p);
        }
    }
    dirs
}

fn load_dll(search_dirs: &[PathBuf], file_name: &str) -> Result<OwnedModule, String> {
    for dir in search_dirs {
        let candidate = dir.join(file_name);
        if candidate.is_file()
            && let Ok(module) = load_dll_path(&candidate)
        {
            return Ok(module);
        }
    }
    load_dll_path(Path::new(file_name)).map_err(|_| {
        format!(
            "FFmpeg runtime library `{file_name}` not found (place FFmpeg 8.x shared DLLs next to mako-media.exe or set MAKO_FFMPEG_DIR)"
        )
    })
}

fn load_dll_path(path: &Path) -> Result<OwnedModule, String> {
    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 DLL path; returned `HMODULE` is freed in Drop.
    let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
        .map_err(|err| format!("LoadLibraryW({}): {err}", path.display()))?;
    Ok(OwnedModule(module))
}

/// Resolves an exported symbol from `module` and transmutes it to function pointer `T`.
///
/// # Safety
/// Caller must ensure `T` is a `extern "C" fn` matching the exact C ABI of `name_nul`.
unsafe fn load_symbol<T: Copy>(module: HMODULE, name_nul: &'static str) -> Result<T, String> {
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    // SAFETY: `name_nul` is NUL-terminated ASCII; `module` is a live `HMODULE`.
    let proc = unsafe { GetProcAddress(module, PCSTR(name_nul.as_ptr())) }.ok_or_else(|| {
        format!(
            "missing FFmpeg symbol `{}`",
            name_nul.trim_end_matches('\0')
        )
    })?;
    // SAFETY: Caller guarantees `T` matches the exported C function signature.
    Ok(unsafe { std::mem::transmute_copy(&proc) })
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    #[test]
    fn abi_constants_and_struct_offsets_match_ffmpeg_8_x64() {
        assert_eq!(AVERROR_EAGAIN, -11);
        assert_eq!(AVERROR_EOF, -0x2046_4F45);
        assert_eq!(size_of::<AVChannelLayout>(), 24);
        assert_eq!(offset_of!(AVChannelLayout, nb_channels), 4);
        assert_eq!(offset_of!(AVChannelLayout, u_mask), 8);
        assert_eq!(offset_of!(AVHWDeviceContext, hwctx), 16);
        assert_eq!(offset_of!(AVD3D11VADeviceContext, device), 0);
        assert_eq!(offset_of!(AVD3D11VADeviceContext, bind_flags), 56);
    }

    #[test]
    fn abi_major_version_check_accepts_exact_and_rejects_mismatch() {
        assert!(verify_major("avutil", (60 << 16) | (8 << 8) | 100, EXPECTED_AVUTIL_MAJOR).is_ok());
        assert!(
            verify_major(
                "swresample",
                (6 << 16) | (1 << 8),
                EXPECTED_SWRESAMPLE_MAJOR
            )
            .is_ok()
        );
        assert!(verify_major("avcodec", 62 << 16, EXPECTED_AVCODEC_MAJOR).is_ok());
        assert!(verify_major("avformat", 62 << 16, EXPECTED_AVFORMAT_MAJOR).is_ok());

        let err = verify_major("avcodec", 61 << 16, EXPECTED_AVCODEC_MAJOR).unwrap_err();
        assert!(err.contains("expected 62, found 61"));
    }
}
