//! Native Windows 11 Media Foundation decoder backend (`mfplat.dll` + `mfreadwrite.dll`).
//!
//! Provides zero-external-dependency playback for standard Windows media containers and codecs
//! (`.mp4`, `.m4v`, `.mov`, `.wmv`, `.avi`, `.mp3`, `.m4a`, `.aac`, `.wav`, `.flac`, `.alac`,
//! `.wma`, `.opus`, and Windows-codec `.mkv`) whenever shared FFmpeg 8.x DLLs are not bundled
//! alongside `mako-media.exe`.
//!
//! Outputs `NV12` video frames directly into [`DecodedVideoFrame`] (consumed by
//! [`crate::media::VideoPresenter`]) and `f32` interleaved PCM through
//! [`crate::media::AudioDspPipeline`] into the lock-free [`crate::media::AudioRingProducer`]
//! feeding [`crate::media::WasapiAudioSink`].

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use media_core::{
    AudioFormat, AudioTrackInfo, BackendEvent, ColorDescriptor, ColorPrimaries, ColorRange,
    ColorSpace, ColorTransfer, DecodeLimits, DecoderMode, MediaBackend, MediaError, MediaMetadata,
    MediaOpenResult, PixelFormat, PlaybackSpeed, SeekGeneration, ThumbnailImage, TrackId,
    TrackInventory, VideoFrameMeta, VideoTrackInfo,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READERF_STREAMTICK,
    MF_VERSION, MF2DBuffer_LockFlags_Read, MFAudioFormat_Float, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFMediaType_Video,
    MFSTARTUP_NOSOCKET, MFShutdown, MFStartup, MFVideoArea, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::{GUID, Interface, PCWSTR};

use super::ffmpeg::{DecodedVideoFrame, WakeCallback};
use crate::media::audio_dsp::AudioDspPipeline;
use crate::media::audio_ring::{AudioClockShared, AudioRingProducer};
use crate::tracker::to_wide_null;

const MAX_BUFFERED_VIDEO_FRAMES: usize = 8;
const MAX_MF_THUMBNAIL_READS: usize = 16;
const AUDIO_BACKPRESSURE_POLL: Duration = Duration::from_millis(4);
const STREAM_VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const STREAM_AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const STREAM_ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const STREAM_SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

struct ComMtaGuard {
    should_uninit: bool,
}

impl ComMtaGuard {
    fn init() -> Self {
        // SAFETY: Balanced with `CoUninitialize` in `Drop` only when `CoInitializeEx` succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Balances a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct MfSessionGuard;

impl MfSessionGuard {
    fn startup() -> Result<Self, MediaError> {
        // SAFETY: Standard Windows Media Foundation reference-counted initialization.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.map_err(|e| {
            MediaError::OpenFailed {
                detail: format!("MFStartup failed: {e}"),
            }
        })?;
        Ok(Self)
    }
}

impl Drop for MfSessionGuard {
    fn drop(&mut self) {
        // SAFETY: Balances `MFStartup`.
        let _ = unsafe { MFShutdown() };
    }
}

#[derive(Default)]
struct PendingCommands {
    seek: Option<(i64, SeekGeneration)>,
    step_forward: u32,
    pending_audio_output: Option<Option<(AudioRingProducer, AudioFormat)>>,
}

impl PendingCommands {
    fn any(&self) -> bool {
        self.seek.is_some() || self.step_forward > 0 || self.pending_audio_output.is_some()
    }
}

struct MfControl {
    stop: AtomicBool,
    playing: AtomicBool,
    speed_bits: AtomicU64,
    drift_bits: AtomicU64,
    has_audio_output: AtomicBool,
    audio_clock: Mutex<Option<Arc<AudioClockShared>>>,
    pending: Mutex<PendingCommands>,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    events: Mutex<VecDeque<BackendEvent>>,
    video_frames: Mutex<VecDeque<DecodedVideoFrame>>,
    event_waker: Option<WakeCallback>,
}

impl MfControl {
    fn new(speed: PlaybackSpeed, drift_ratio: f64, event_waker: Option<WakeCallback>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            speed_bits: AtomicU64::new((speed.as_f32() as f64).to_bits()),
            drift_bits: AtomicU64::new(drift_ratio.to_bits()),
            has_audio_output: AtomicBool::new(false),
            audio_clock: Mutex::new(None),
            pending: Mutex::new(PendingCommands::default()),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            events: Mutex::new(VecDeque::new()),
            video_frames: Mutex::new(VecDeque::new()),
            event_waker,
        }
    }

    fn speed(&self) -> PlaybackSpeed {
        PlaybackSpeed::new(f64::from_bits(self.speed_bits.load(Ordering::Acquire)) as f32)
    }

    fn drift_ratio(&self) -> f64 {
        f64::from_bits(self.drift_bits.load(Ordering::Acquire))
    }

    fn wake(&self) {
        let _guard = self
            .wake_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.wake_cv.notify_all();
    }

    /// Sleeps until `wake`, or for `at_most`. What was asked is looked at again under the lock
    /// `wake` takes: a call that came just before would be slept through, and `shutdown` would
    /// then wait for this thread for ever.
    fn sleep(&self, at_most: Option<Duration>, was_playing: bool) {
        let guard = self
            .wake_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire)
            || self.playing.load(Ordering::Acquire) != was_playing
            || self
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .any()
        {
            return;
        }
        match at_most {
            Some(at_most) => drop(self.wake_cv.wait_timeout(guard, at_most)),
            None => drop(self.wake_cv.wait(guard)),
        }
    }

    fn push_event(&self, event: BackendEvent) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(event);
        if let Some(waker) = &self.event_waker {
            waker();
        }
    }

    fn push_video_frame(&self, frame: DecodedVideoFrame) {
        let mut q = self
            .video_frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if q.len() >= MAX_BUFFERED_VIDEO_FRAMES * 2 {
            q.pop_front();
        }
        q.push_back(frame);
        drop(q);
        if let Some(waker) = &self.event_waker {
            waker();
        }
    }

    fn clear_video_frames(&self) {
        self.video_frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn video_queue_len(&self) -> usize {
        self.video_frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

struct ActiveMfSession {
    control: Arc<MfControl>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveMfSession {
    fn shutdown(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        self.control.wake();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Native Windows 11 Media Foundation implementation of [`MediaBackend`].
pub struct MediaFoundationBackend {
    event_waker: Option<WakeCallback>,
    staged_events: VecDeque<BackendEvent>,
    staged_audio_output: Option<(AudioRingProducer, AudioFormat)>,
    speed: PlaybackSpeed,
    drift_ratio: f64,
    active_generation: SeekGeneration,
    active: Option<ActiveMfSession>,
}

impl Default for MediaFoundationBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaFoundationBackend {
    pub fn new() -> Self {
        Self {
            event_waker: None,
            staged_events: VecDeque::new(),
            staged_audio_output: None,
            speed: PlaybackSpeed::NORMAL,
            drift_ratio: 1.0,
            active_generation: SeekGeneration::INITIAL,
            active: None,
        }
    }

    pub fn with_event_waker(mut self, waker: WakeCallback) -> Self {
        self.event_waker = Some(waker);
        self
    }

    pub fn set_audio_producer(&mut self, producer: AudioRingProducer, format: AudioFormat) {
        if let Some(active) = &self.active {
            let clock = Arc::clone(producer.shared());
            *active
                .control
                .audio_clock
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(clock);
            active
                .control
                .has_audio_output
                .store(true, Ordering::Release);
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.pending_audio_output = Some(Some((producer, format)));
            }
            active.control.wake();
        } else {
            self.staged_audio_output = Some((producer, format));
        }
    }

    pub fn clear_audio_producer(&mut self) {
        self.staged_audio_output = None;
        if let Some(active) = &self.active {
            active
                .control
                .has_audio_output
                .store(false, Ordering::Release);
            *active
                .control
                .audio_clock
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.pending_audio_output = Some(None);
            }
            active.control.wake();
        }
    }

    pub fn set_drift_ratio(&mut self, relative_ratio: f64) {
        let ratio = if relative_ratio.is_finite() {
            relative_ratio.clamp(0.95, 1.05)
        } else {
            1.0
        };
        self.drift_ratio = ratio;
        if let Some(active) = &self.active {
            active
                .control
                .drift_bits
                .store(ratio.to_bits(), Ordering::Release);
        }
    }

    pub fn peek_video_frame_meta(&self) -> Option<VideoFrameMeta> {
        self.active.as_ref().and_then(|active| {
            active
                .control
                .video_frames
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .front()
                .map(|f| f.meta)
        })
    }

    pub fn pop_video_frame(&mut self) -> Option<DecodedVideoFrame> {
        let frame = self.active.as_ref().and_then(|active| {
            active
                .control
                .video_frames
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
        });
        if frame.is_some()
            && let Some(active) = &self.active
        {
            active.control.wake();
        }
        frame
    }

    fn stop_active(&mut self) {
        if let Some(mut active) = self.active.take() {
            active.shutdown();
            let mut evs = active
                .control
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            evs.clear();
        }
    }
}

impl Drop for MediaFoundationBackend {
    fn drop(&mut self) {
        self.stop_active();
    }
}

impl MediaBackend for MediaFoundationBackend {
    fn open(&mut self, path: &Path, generation: SeekGeneration, limits: &DecodeLimits) {
        self.stop_active();
        self.active_generation = generation;
        if !path.is_file() {
            self.staged_events.push_back(BackendEvent::Error {
                generation,
                error: MediaError::NotFound {
                    path: path.to_string_lossy().into_owned(),
                },
            });
            if let Some(waker) = &self.event_waker {
                waker();
            }
            return;
        }

        let control = Arc::new(MfControl::new(
            self.speed,
            self.drift_ratio,
            self.event_waker.clone(),
        ));
        if let Some((prod, fmt)) = self.staged_audio_output.take() {
            let clock = Arc::clone(prod.shared());
            *control
                .audio_clock
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(clock);
            control.has_audio_output.store(true, Ordering::Release);
            control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending_audio_output = Some(Some((prod, fmt)));
        }

        let path_owned = path.to_path_buf();
        let limits_owned = *limits;
        let ctrl_worker = Arc::clone(&control);
        let thread = thread::Builder::new()
            .name("mako-media-mf".into())
            .spawn(move || {
                run_mf_worker(path_owned, generation, limits_owned, ctrl_worker);
            })
            .ok();

        if thread.is_none() {
            self.staged_events.push_back(BackendEvent::Error {
                generation,
                error: MediaError::OpenFailed {
                    detail: "failed to spawn Media Foundation worker thread".to_string(),
                },
            });
            if let Some(waker) = &self.event_waker {
                waker();
            }
            return;
        }

        self.active = Some(ActiveMfSession { control, thread });
    }

    fn play(&mut self) {
        if let Some(active) = &self.active {
            active.control.playing.store(true, Ordering::Release);
            active.control.wake();
        }
    }

    fn pause(&mut self) {
        if let Some(active) = &self.active {
            active.control.playing.store(false, Ordering::Release);
            active.control.wake();
        }
    }

    fn close(&mut self) {
        self.stop_active();
    }

    fn seek(&mut self, target_us: i64, generation: SeekGeneration) {
        self.active_generation = generation;
        if let Some(active) = &self.active {
            active.control.clear_video_frames();
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.seek = Some((target_us, generation));
                pending.step_forward = 0;
            }
            active.control.wake();
        }
    }

    fn step_frame(&mut self, forward: bool) {
        if !forward {
            return;
        }
        if let Some(active) = &self.active {
            active.control.playing.store(false, Ordering::Release);
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.step_forward = pending.step_forward.saturating_add(1);
            }
            active.control.wake();
        }
    }

    fn set_speed(&mut self, speed: PlaybackSpeed) {
        self.speed = speed;
        if let Some(active) = &self.active {
            active
                .control
                .speed_bits
                .store((speed.as_f32() as f64).to_bits(), Ordering::Release);
        }
    }

    fn select_audio_track(&mut self, _track: Option<TrackId>) {}

    fn select_subtitle_track(&mut self, _track: Option<TrackId>) {}

    fn poll_events(&mut self, out: &mut Vec<BackendEvent>) {
        while let Some(ev) = self.staged_events.pop_front() {
            out.push(ev);
        }
        if let Some(active) = &self.active {
            let mut q = active
                .control
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            while let Some(ev) = q.pop_front() {
                out.push(ev);
            }
        }
    }
}

struct VideoStreamInfo {
    width: u32,
    height: u32,
    /// Rows of brightness in memory. A decoder works in blocks: 1080 rows come as 1088.
    coded_height: u32,
    stride: i32,
    sar_num: u32,
    sar_den: u32,
    fps_num: u32,
    fps_den: u32,
    color: ColorDescriptor,
}

struct AudioStreamInfo {
    sample_rate: u32,
    channels: u16,
}

fn unpack_u64_pair(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
}

/// Converts Windows Media Foundation color attributes into Mako's [`ColorDescriptor`].
pub(crate) fn map_mf_color_descriptor(
    yuv_matrix: Option<u32>,
    primaries: Option<u32>,
    transfer: Option<u32>,
    nominal_range: Option<u32>,
    width: u32,
    height: u32,
) -> ColorDescriptor {
    let is_hd = width >= 1280 || height >= 720;
    // MFVideoTransferMatrix: 1 = BT709, 2 = BT601, 4 = BT2020_10, 5 = BT2020_12.
    let space = match yuv_matrix {
        Some(1) => ColorSpace::Bt709,
        Some(2) => ColorSpace::Bt601,
        Some(4 | 5) => ColorSpace::Bt2020Ncl,
        _ => {
            if is_hd {
                ColorSpace::Bt709
            } else {
                ColorSpace::Bt601
            }
        }
    };
    // MFVideoPrimaries: 2 = BT709, 4 = BT470_2_SysBG (PAL), 5 = SMPTE170M (NTSC), 9 = BT2020.
    let prim = match primaries {
        Some(2) => ColorPrimaries::Bt709,
        Some(4) => ColorPrimaries::Bt601Pal,
        Some(5) => ColorPrimaries::Bt601Ntsc,
        Some(9) => ColorPrimaries::Bt2020,
        _ => {
            if is_hd {
                ColorPrimaries::Bt709
            } else {
                ColorPrimaries::Bt601Ntsc
            }
        }
    };
    // MFVideoTransferFunction: 5 = 709, 15 = 2084 (PQ), 16 = HLG.
    let xfer = match transfer {
        Some(15) => ColorTransfer::Smpte2084Pq,
        Some(16) => ColorTransfer::AribStdB67Hlg,
        _ => ColorTransfer::Bt709,
    };
    // MFNominalRange: 1 = 0..255 (Full), 2 = 16..235 (Limited).
    let range = match nominal_range {
        Some(1) => ColorRange::Full,
        _ => ColorRange::Limited,
    };
    ColorDescriptor {
        space,
        primaries: prim,
        transfer: xfer,
        range,
        bit_depth: 8,
        hdr_metadata: None,
    }
}

/// The part of the picture that is meant to be seen: what is past it would show as a green edge.
fn shown_size(mt: &IMFMediaType, width: u32, height: u32) -> (u32, u32) {
    let mut area = MFVideoArea::default();
    let mut len = 0u32;
    // SAFETY: `area` is plain data, written up to its own size.
    let read = unsafe {
        let bytes = std::slice::from_raw_parts_mut(
            (&raw mut area).cast::<u8>(),
            std::mem::size_of::<MFVideoArea>(),
        );
        mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, Some(&raw mut len))
    };
    if read.is_err() || len as usize != std::mem::size_of::<MFVideoArea>() {
        return (width, height);
    }
    shown_within(
        (width, height),
        (area.OffsetX.value, area.OffsetY.value),
        (area.Area.cx, area.Area.cy),
    )
}

/// `shown` when it starts at the corner of `whole` and fits in it, or `whole`.
fn shown_within(whole: (u32, u32), offset: (i16, i16), shown: (i32, i32)) -> (u32, u32) {
    match (u32::try_from(shown.0), u32::try_from(shown.1)) {
        (Ok(w @ 1..), Ok(h @ 1..)) if offset == (0, 0) && w <= whole.0 && h <= whole.1 => (w, h),
        _ => whole,
    }
}

fn read_video_info(mt: &IMFMediaType) -> Option<VideoStreamInfo> {
    // SAFETY: Standard Media Foundation read-only attribute queries on a valid `IMFMediaType`.
    let packed_size = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()?;
    let (coded_width, coded_height) = unpack_u64_pair(packed_size);
    if coded_width == 0 || coded_height == 0 {
        return None;
    }
    let (width, height) = shown_size(mt, coded_width, coded_height);
    let stride = unsafe { mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .ok()
        .map(|raw| raw as i32)
        .filter(|&s| s != 0)
        .unwrap_or(coded_width as i32);
    let (fps_num, fps_den) = unsafe { mt.GetUINT64(&MF_MT_FRAME_RATE) }
        .ok()
        .map(unpack_u64_pair)
        .filter(|&(n, d)| n > 0 && d > 0)
        .unwrap_or((30, 1));
    let (sar_num, sar_den) = unsafe { mt.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO) }
        .ok()
        .map(unpack_u64_pair)
        .filter(|&(n, d)| n > 0 && d > 0)
        .unwrap_or((1, 1));
    let yuv_matrix = unsafe { mt.GetUINT32(&MF_MT_YUV_MATRIX) }.ok();
    let primaries = unsafe { mt.GetUINT32(&MF_MT_VIDEO_PRIMARIES) }.ok();
    let transfer = unsafe { mt.GetUINT32(&MF_MT_TRANSFER_FUNCTION) }.ok();
    let nominal_range = unsafe { mt.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) }.ok();
    let color = map_mf_color_descriptor(
        yuv_matrix,
        primaries,
        transfer,
        nominal_range,
        width,
        height,
    );
    Some(VideoStreamInfo {
        width,
        height,
        coded_height,
        stride,
        sar_num,
        sar_den,
        fps_num,
        fps_den,
        color,
    })
}

fn configure_video_stream(reader: &IMFSourceReader) -> Option<VideoStreamInfo> {
    // Probe whether a video stream exists.
    // SAFETY: Queries native media type of the first video stream.
    let _native = unsafe { reader.GetNativeMediaType(STREAM_VIDEO, 0) }.ok()?;
    // SAFETY: Selects the first video stream and requests NV12 output.
    unsafe {
        let _ = reader.SetStreamSelection(STREAM_VIDEO, true);
        let target = MFCreateMediaType().ok()?;
        target.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
        target.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).ok()?;
        reader
            .SetCurrentMediaType(STREAM_VIDEO, None, &target)
            .ok()?;
        let negotiated = reader.GetCurrentMediaType(STREAM_VIDEO).ok()?;
        read_video_info(&negotiated)
    }
}

fn configure_audio_stream(reader: &IMFSourceReader) -> Option<AudioStreamInfo> {
    // SAFETY: Queries native media type of the first audio stream and configures IEEE float PCM.
    let native = unsafe { reader.GetNativeMediaType(STREAM_AUDIO, 0) }.ok()?;
    let native_rate = unsafe { native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }
        .unwrap_or(48_000)
        .clamp(8_000, 192_000);
    let native_channels = unsafe { native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }
        .unwrap_or(2)
        .clamp(1, 2);

    unsafe {
        let _ = reader.SetStreamSelection(STREAM_AUDIO, true);
        let target = MFCreateMediaType().ok()?;
        target.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
        target.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).ok()?;
        let _ = target.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32);
        let _ = target.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, native_channels);
        let _ = target.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, native_rate);
        if reader
            .SetCurrentMediaType(STREAM_AUDIO, None, &target)
            .is_err()
        {
            // Fallback: let MF choose its preferred float channel count & sample rate.
            let loose = MFCreateMediaType().ok()?;
            loose.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
            loose.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).ok()?;
            reader
                .SetCurrentMediaType(STREAM_AUDIO, None, &loose)
                .ok()?;
        }
        let negotiated = reader.GetCurrentMediaType(STREAM_AUDIO).ok()?;
        let sample_rate = unsafe_get_u32(&negotiated, &MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .unwrap_or(native_rate)
            .clamp(8_000, 192_000);
        let channels = unsafe_get_u32(&negotiated, &MF_MT_AUDIO_NUM_CHANNELS)
            .unwrap_or(native_channels)
            .clamp(1, 8) as u16;
        Some(AudioStreamInfo {
            sample_rate,
            channels,
        })
    }
}

fn unsafe_get_u32(mt: &IMFMediaType, key: &GUID) -> Option<u32> {
    // SAFETY: Standard read-only attribute query on a live `IMFMediaType`.
    unsafe { mt.GetUINT32(key) }.ok()
}

fn query_duration_us(reader: &IMFSourceReader) -> Option<i64> {
    // SAFETY: Queries `MF_PD_DURATION` (100-ns ticks) from the source presentation descriptor.
    let pv = unsafe { reader.GetPresentationAttribute(STREAM_SOURCE, &MF_PD_DURATION) }.ok()?;
    let ticks = u64::try_from(&pv)
        .ok()
        .or_else(|| i64::try_from(&pv).ok().and_then(|v| u64::try_from(v).ok()))?;
    if ticks == 0 {
        None
    } else {
        Some((ticks / 10) as i64)
    }
}

fn open_source_reader(path: &Path) -> Result<IMFSourceReader, MediaError> {
    let mut attrs: Option<IMFAttributes> = None;
    // SAFETY: Allocates an `IMFAttributes` store for configuring the MF source reader.
    unsafe { MFCreateAttributes(&raw mut attrs, 2) }.map_err(|e| MediaError::OpenFailed {
        detail: format!("MFCreateAttributes failed: {e}"),
    })?;
    let attrs = attrs.ok_or_else(|| MediaError::OpenFailed {
        detail: "MFCreateAttributes returned null".to_string(),
    })?;
    // Enable Media Foundation's built-in video processor so any supported codec outputs NV12.
    // SAFETY: Sets a standard UINT32 attribute on `attrs`.
    let _ = unsafe { attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) };

    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: `wide` is NUL-terminated UTF-16 and outlives the `MFCreateSourceReaderFromURL` call.
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), Some(&attrs)) }
        .map_err(|e| MediaError::OpenFailed {
            detail: format!("Media Foundation could not open `{}`: {e}", path.display()),
        })?;
    // Deselect all streams initially so only the first video & audio streams are decoded.
    // SAFETY: Standard stream selection call on a newly created `IMFSourceReader`.
    let _ = unsafe { reader.SetStreamSelection(STREAM_ALL, false) };
    Ok(reader)
}

/// Copies the rows of an NV12 picture that are meant to be seen, brightness and then colour.
/// `first` is where the first row starts in `raw`; with a negative `pitch` they go backwards. The
/// colour comes after `coded_height` rows of brightness.
/// `None` when a row is not whole inside `raw`: a file can say a size that its pictures do not have.
fn copy_nv12_rows(
    raw: &[u8],
    first: usize,
    pitch: isize,
    (width, height, coded_height): (u32, u32, u32),
    out: &mut Vec<u8>,
) -> Option<(u32, usize)> {
    // Colours come in pairs: a row of an odd width has a byte more.
    let stride = width.checked_next_multiple_of(2)?;
    let row_bytes = stride as usize;
    let (bright, colour) = (height as usize, height.div_ceil(2) as usize);
    if pitch.unsigned_abs() < row_bytes || raw.len() / row_bytes.max(1) < bright + colour {
        return None;
    }
    out.clear();
    out.reserve(row_bytes * (bright + colour));
    let coded = coded_height.max(height) as usize;
    for row in (0..bright).chain(coded..coded + colour) {
        let at = first.checked_add_signed((row as isize).checked_mul(pitch)?)?;
        out.extend_from_slice(raw.get(at..at.checked_add(row_bytes)?)?);
    }
    Some((stride, row_bytes * bright))
}

/// Extracts a decoded NV12 `IMFSample` into the reusable `out` scratch buffer, returning
/// `(stride_bytes, y_plane_bytes)`.
fn extract_nv12_into(
    sample: &IMFSample,
    info: &VideoStreamInfo,
    out: &mut Vec<u8>,
) -> Option<(u32, usize)> {
    // SAFETY: Converts sample buffers into a single contiguous `IMFMediaBuffer`.
    let buffer: IMFMediaBuffer = unsafe { sample.ConvertToContiguousBuffer() }.ok()?;
    let size = (info.width, info.height, info.coded_height);

    // Prefer `IMF2DBuffer2::Lock2DSize`, for the exact pitch and for where the buffer ends.
    if let Ok(buf2d) = buffer.cast::<IMF2DBuffer2>() {
        let mut scanline0: *mut u8 = std::ptr::null_mut();
        let mut start: *mut u8 = std::ptr::null_mut();
        let mut pitch: i32 = 0;
        let mut len: u32 = 0;
        // SAFETY: Locks the 2D NV12 buffer to read; unlocked below, whatever comes of the copy.
        let locked = unsafe {
            buf2d.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &raw mut scanline0,
                &raw mut pitch,
                &raw mut start,
                &raw mut len,
            )
        };
        if locked.is_ok() {
            let result = if start.is_null() {
                None
            } else {
                // SAFETY: `start` has `len` readable bytes for as long as the buffer is locked.
                let raw = unsafe { std::slice::from_raw_parts(start, len as usize) };
                (scanline0 as usize)
                    .checked_sub(start as usize)
                    .and_then(|first| copy_nv12_rows(raw, first, pitch as isize, size, out))
            };
            // SAFETY: Balances `Lock2DSize`.
            let _ = unsafe { buf2d.Unlock2D() };
            if result.is_some() {
                return result;
            }
        }
    }

    // Fallback: linear `IMFMediaBuffer::Lock`.
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    // SAFETY: Locks buffer memory; unlocked immediately after copying.
    unsafe { buffer.Lock(&raw mut ptr, None, Some(&raw mut cur_len)) }.ok()?;
    let result = if ptr.is_null() {
        None
    } else {
        // SAFETY: `ptr` points to `cur_len` valid readable bytes while locked.
        let raw = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
        let pitch = info.stride.unsigned_abs().max(info.width) as isize;
        copy_nv12_rows(raw, 0, pitch, size, out)
    };
    // SAFETY: Balances `buffer.Lock`.
    let _ = unsafe { buffer.Unlock() };
    result
}

fn extract_nv12_frame(
    sample: &IMFSample,
    info: &VideoStreamInfo,
    pts_us: i64,
    duration_us: Option<i64>,
    generation: SeekGeneration,
) -> Option<DecodedVideoFrame> {
    let mut out = Vec::new();
    let (stride, y_bytes) = extract_nv12_into(sample, info, &mut out)?;
    Some(DecodedVideoFrame::from_nv12(
        VideoFrameMeta {
            pts_us,
            duration_us,
            width: info.width,
            height: info.height,
            format: PixelFormat::Nv12,
            color: info.color,
            generation,
        },
        out,
        stride,
        y_bytes,
    ))
}

fn extract_audio_f32_into(
    sample: &IMFSample,
    out: &mut Vec<f32>,
    src_channels: u16,
    dst_channels: u16,
) {
    out.clear();
    // SAFETY: Converts sample into a contiguous buffer for linear read.
    let Ok(buffer) = (unsafe { sample.ConvertToContiguousBuffer() }) else {
        return;
    };
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    // SAFETY: Locks buffer for read; unlocked immediately after copying.
    if unsafe { buffer.Lock(&raw mut ptr, None, Some(&raw mut cur_len)) }.is_err() {
        return;
    }
    if !ptr.is_null() && cur_len >= 4 {
        // SAFETY: `ptr` points to `cur_len` valid readable bytes while locked.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
        let src_ch = src_channels.max(1) as usize;
        let dst_ch = dst_channels.max(1) as usize;
        if src_ch == dst_ch {
            out.reserve(bytes.len() / 4);
            let samples = bytes.as_chunks::<4>().0;
            out.extend(samples.iter().map(|b| f32::from_le_bytes(*b)));
        } else {
            // Simple downmix / mono-to-stereo conversion when stream channel count differs.
            let frame_bytes = src_ch * 4;
            let frames = bytes.len() / frame_bytes;
            out.reserve(frames * dst_ch);
            for frame in bytes.chunks_exact(frame_bytes) {
                let mut ch_vals = [0.0f32; 8];
                for (value, b) in ch_vals.iter_mut().zip(frame.as_chunks::<4>().0) {
                    *value = f32::from_le_bytes(*b);
                }
                match dst_ch {
                    1 => {
                        let sum: f32 = ch_vals[..src_ch.min(8)].iter().sum();
                        out.push(sum / src_ch.min(8) as f32);
                    }
                    2 => {
                        if src_ch == 1 {
                            out.push(ch_vals[0]);
                            out.push(ch_vals[0]);
                        } else {
                            out.push(ch_vals[0]);
                            out.push(ch_vals[1]);
                        }
                    }
                    _ => {
                        for i in 0..dst_ch {
                            out.push(ch_vals[i.min(src_ch.min(8) - 1)]);
                        }
                    }
                }
            }
        }
    }
    // SAFETY: Balances `buffer.Lock`.
    let _ = unsafe { buffer.Unlock() };
}

/// Decoded sound the ring has no room for yet.
#[derive(Default)]
struct AudioCarry {
    samples: Vec<f32>,
    sent: usize,
    end_pts_us: i64,
}

impl AudioCarry {
    fn is_empty(&self) -> bool {
        self.sent >= self.samples.len()
    }

    fn clear(&mut self) {
        self.samples.clear();
        self.sent = 0;
    }

    /// Takes the sound that starts at `pts_us`, in place of what was there.
    fn fill(&mut self, samples: &[f32], pts_us: i64, channels: usize, sample_rate: u32) {
        self.clear();
        self.samples.extend_from_slice(samples);
        let frames = (samples.len() / channels.max(1)) as i64;
        self.end_pts_us = pts_us.saturating_add(frames * 1_000_000 / i64::from(sample_rate.max(1)));
    }

    /// Hands over what fits now. It never waits: a pause, a step or another device that comes
    /// while the ring is full is then answered at once.
    fn push(&mut self, producer: &mut AudioRingProducer, channels: usize) {
        let channels = channels.max(1);
        if self.samples.len() - self.sent.min(self.samples.len()) < channels {
            self.clear();
            return;
        }
        self.sent +=
            producer.push_interleaved(&self.samples[self.sent..], self.end_pts_us) * channels;
    }
}

fn run_mf_worker(
    path: std::path::PathBuf,
    initial_gen: SeekGeneration,
    limits: DecodeLimits,
    control: Arc<MfControl>,
) {
    let _com = ComMtaGuard::init();
    let _mf = match MfSessionGuard::startup() {
        Ok(g) => g,
        Err(error) => {
            control.push_event(BackendEvent::Error {
                generation: initial_gen,
                error,
            });
            return;
        }
    };

    let reader = match open_source_reader(&path) {
        Ok(r) => r,
        Err(error) => {
            control.push_event(BackendEvent::Error {
                generation: initial_gen,
                error,
            });
            return;
        }
    };

    let mut video_info = configure_video_stream(&reader);
    if let Some(vi) = &video_info
        && !limits.accepts_dimensions(vi.width, vi.height)
    {
        control.push_event(BackendEvent::Error {
            generation: initial_gen,
            error: MediaError::StreamLimitExceeded {
                detail: format!(
                    "video {}x{} exceeds limit {}x{}",
                    vi.width, vi.height, limits.max_width, limits.max_height
                ),
            },
        });
        return;
    }

    let mut audio_info = configure_audio_stream(&reader);
    if video_info.is_none() && audio_info.is_none() {
        control.push_event(BackendEvent::Error {
            generation: initial_gen,
            error: MediaError::UnsupportedFormat {
                detail: format!("no playable video or audio stream in `{}`", path.display()),
            },
        });
        return;
    }

    let duration_us = query_duration_us(&reader);
    // Media Foundation gives no name that says something to a person; the file's kind does.
    let kind = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut tracks = TrackInventory::default();
    if let Some(vi) = &video_info {
        let fps = (vi.fps_num as f32) / (vi.fps_den.max(1) as f32);
        tracks.video.push(VideoTrackInfo {
            id: TrackId(0),
            codec: kind.clone(),
            width: vi.width,
            height: vi.height,
            frame_rate_fps: if fps.is_finite() && fps > 0.0 {
                Some(fps)
            } else {
                None
            },
            sar_num: vi.sar_num,
            sar_den: vi.sar_den,
            color: vi.color,
            title: None,
            is_default: true,
        });
    }
    if let Some(ai) = &audio_info {
        tracks.audio.push(AudioTrackInfo {
            id: TrackId(1),
            codec: kind.clone(),
            language: None,
            title: None,
            sample_rate: ai.sample_rate,
            channels: ai.channels.clamp(1, 2),
            is_default: true,
        });
    }

    let metadata = MediaMetadata {
        title: path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string),
        duration_us,
        has_video: video_info.is_some(),
        has_audio: audio_info.is_some(),
        ..MediaMetadata::default()
    };

    let video_color = video_info.as_ref().map(|vi| vi.color);

    control.push_event(BackendEvent::Opened(Box::new(MediaOpenResult {
        generation: initial_gen,
        metadata,
        tracks,
        decoder_mode: DecoderMode::SoftwareConfigured,
        video_color,
    })));

    let mut active_gen = initial_gen;
    let mut video_eos = video_info.is_none();
    let mut audio_eos = audio_info.is_none();
    let mut eos_emitted = false;
    let mut need_initial_video_frame = video_info.is_some();
    let mut last_video_pts_us: i64 = 0;

    let mut audio_output: Option<(AudioRingProducer, AudioFormat)> = None;
    let mut dsp: Option<AudioDspPipeline> = None;
    let mut pcm_scratch: Vec<f32> = Vec::new();
    let mut dsp_out: Vec<f32> = Vec::new();
    let mut carry = AudioCarry::default();

    while !control.stop.load(Ordering::Acquire) {
        // 1. Drain pending control commands (audio producer swap, seek, step).
        let (pending_seek, step_forward) = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(swap) = pending.pending_audio_output.take() {
                audio_output = swap;
                carry.clear();
                dsp = audio_output.as_ref().zip(audio_info.as_ref()).and_then(
                    |((_, out_fmt), ai)| {
                        AudioDspPipeline::new(ai.sample_rate, out_fmt.sample_rate, out_fmt.channels)
                            .ok()
                    },
                );
            }
            let seek = pending.seek.take();
            let step = if pending.step_forward > 0 {
                pending.step_forward -= 1;
                true
            } else {
                false
            };
            (seek, step)
        };

        if let Some((target_us, seek_gen)) = pending_seek {
            active_gen = seek_gen;
            let clamped_us = match duration_us {
                Some(dur) if dur > 0 => target_us.clamp(0, dur),
                _ => target_us.max(0),
            };
            let ticks = clamped_us.saturating_mul(10);
            let pos_var = PROPVARIANT::from(ticks);
            // SAFETY: Seeks `IMFSourceReader` to `pos_var` (100-ns ticks, `GUID_NULL` time format).
            let seek_res = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &pos_var) };
            control.clear_video_frames();
            carry.clear();
            if let Some((prod, _)) = audio_output.as_mut() {
                prod.request_flush();
            }
            if let Some(pipeline) = dsp.as_mut() {
                pipeline.reset();
            }
            video_eos = video_info.is_none();
            audio_eos = audio_info.is_none();
            eos_emitted = false;
            need_initial_video_frame = video_info.is_some();
            let _ = &mut last_video_pts_us;
            last_video_pts_us = clamped_us;

            match seek_res {
                Ok(()) => {
                    control.push_event(BackendEvent::SeekCompleted {
                        generation: seek_gen,
                        position_us: clamped_us,
                    });
                }
                Err(e) => {
                    control.push_event(BackendEvent::Error {
                        generation: seek_gen,
                        error: MediaError::SeekFailed {
                            detail: format!("Media Foundation seek failed: {e}"),
                        },
                    });
                }
            }
            continue;
        }

        let is_playing = control.playing.load(Ordering::Acquire);
        if is_playing && let Some((prod, out_fmt)) = audio_output.as_mut() {
            carry.push(prod, out_fmt.channels as usize);
        }
        let want_video = !video_eos
            && (need_initial_video_frame
                || step_forward
                || (is_playing && control.video_queue_len() < MAX_BUFFERED_VIDEO_FRAMES));
        let want_audio = !audio_eos
            && is_playing
            && carry.is_empty()
            && audio_output
                .as_ref()
                .is_some_and(|(prod, _)| prod.available_frames() > 512);

        if !want_video && !want_audio {
            if is_playing && video_eos && audio_eos && carry.is_empty() && !eos_emitted {
                eos_emitted = true;
                control.push_event(BackendEvent::EndOfStream {
                    generation: active_gen,
                });
            }
            // 0% CPU while paused or at the end, until Play, Seek, Step or Stop.
            let decoding = is_playing && !(video_eos && audio_eos && carry.is_empty());
            control.sleep(decoding.then_some(AUDIO_BACKPRESSURE_POLL), is_playing);
            continue;
        }

        // 2. Decode one video frame if needed.
        if want_video {
            let mut flags = 0u32;
            let mut timestamp_100ns = 0i64;
            let mut sample_opt: Option<IMFSample> = None;
            // SAFETY: Reads next decoded NV12 video sample from the first video stream.
            let hr = unsafe {
                reader.ReadSample(
                    STREAM_VIDEO,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut timestamp_100ns),
                    Some(&raw mut sample_opt),
                )
            };
            if let Err(e) = hr {
                control.push_event(BackendEvent::Error {
                    generation: active_gen,
                    error: MediaError::DecodeFailed {
                        detail: format!("Media Foundation video decode failed: {e}"),
                    },
                });
                video_eos = true;
            } else {
                if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0
                    && let Ok(mt) = unsafe { reader.GetCurrentMediaType(STREAM_VIDEO) }
                    && let Some(updated) = read_video_info(&mt)
                {
                    // A size that grows midway answers to the same limits as the first one.
                    let fits = limits.accepts_dimensions(updated.width, updated.height);
                    video_info = fits.then_some(updated);
                }
                if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 || video_info.is_none() {
                    video_eos = true;
                }
                if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    video_eos = true;
                    need_initial_video_frame = false;
                } else if let Some(sample) = sample_opt
                    && let Some(vi) = &video_info
                {
                    let pts_us = (timestamp_100ns / 10).max(0);
                    let dur_us = unsafe { sample.GetSampleDuration() }
                        .ok()
                        .map(|d| (d / 10).max(0));
                    if let Some(frame) = extract_nv12_frame(&sample, vi, pts_us, dur_us, active_gen)
                    {
                        last_video_pts_us = pts_us;
                        need_initial_video_frame = false;
                        control.push_video_frame(frame);
                        if step_forward {
                            control.push_event(BackendEvent::PositionUpdated {
                                generation: active_gen,
                                position_us: pts_us,
                            });
                        }
                    }
                }
            }
        }

        // 3. Decode one audio sample if playing and ring has room.
        if want_audio {
            let mut flags = 0u32;
            let mut timestamp_100ns = 0i64;
            let mut sample_opt: Option<IMFSample> = None;
            // SAFETY: Reads next decoded IEEE float audio sample from the first audio stream.
            let hr = unsafe {
                reader.ReadSample(
                    STREAM_AUDIO,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut timestamp_100ns),
                    Some(&raw mut sample_opt),
                )
            };
            if let Err(e) = hr {
                control.push_event(BackendEvent::Error {
                    generation: active_gen,
                    error: MediaError::DecodeFailed {
                        detail: format!("Media Foundation audio decode failed: {e}"),
                    },
                });
                audio_eos = true;
            } else {
                if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0
                    && let Ok(mt) = unsafe { reader.GetCurrentMediaType(STREAM_AUDIO) }
                {
                    let sr = unsafe_get_u32(&mt, &MF_MT_AUDIO_SAMPLES_PER_SECOND)
                        .unwrap_or(48_000)
                        .clamp(8_000, 192_000);
                    let ch = unsafe_get_u32(&mt, &MF_MT_AUDIO_NUM_CHANNELS)
                        .unwrap_or(2)
                        .clamp(1, 8) as u16;
                    audio_info = Some(AudioStreamInfo {
                        sample_rate: sr,
                        channels: ch,
                    });
                    if let Some((_, out_fmt)) = &audio_output {
                        dsp = AudioDspPipeline::new(sr, out_fmt.sample_rate, out_fmt.channels).ok();
                    }
                }
                if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                    audio_eos = true;
                }
                if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    audio_eos = true;
                } else if let Some(sample) = sample_opt
                    && let Some(ai) = &audio_info
                    && let Some((prod, out_fmt)) = audio_output.as_mut()
                {
                    let pts_us = (timestamp_100ns / 10).max(0);
                    extract_audio_f32_into(
                        &sample,
                        &mut pcm_scratch,
                        ai.channels,
                        out_fmt.channels,
                    );
                    if !pcm_scratch.is_empty() {
                        let out_ch = out_fmt.channels as usize;
                        let out_slice: &[f32] = if let Some(pipeline) = dsp.as_mut() {
                            let speed = control.speed();
                            let drift = control.drift_ratio();
                            pipeline.set_speed(speed);
                            pipeline.set_drift_ratio(drift);
                            dsp_out.clear();
                            if pipeline.process(&pcm_scratch, &mut dsp_out).is_ok() {
                                &dsp_out
                            } else {
                                &pcm_scratch
                            }
                        } else {
                            &pcm_scratch
                        };
                        carry.fill(out_slice, pts_us, out_ch, out_fmt.sample_rate);
                        carry.push(prod, out_ch);
                    }
                }
            }
        }
    }
}

/// Stateful Windows Media Foundation thumbnail reader kept open for the lifetime of a
/// single video file on the thumbnail worker thread.
///
/// Opens the container and configures the NV12 video decoder once, reuses a single NV12 scratch
/// buffer across scrubs, skips `MF_SOURCE_READERF_STREAMTICK` / format-change notifications
/// emitted after seeks, and checks `should_abort` so stale hover buckets cancel immediately.
pub(crate) struct MfThumbnailReader {
    // Declaration order guarantees `reader` drops BEFORE `MFShutdown` and `CoUninitialize`.
    reader: IMFSourceReader,
    info: VideoStreamInfo,
    nv12_scratch: Vec<u8>,
    _mf: MfSessionGuard,
    _com: ComMtaGuard,
}

impl MfThumbnailReader {
    /// Opens `path` for keyframe thumbnail decoding, returning `None` immediately when the file
    /// does not exist or contains no video stream (e.g. audio-only `.mp3`/`.wav`/`.flac`).
    pub(crate) fn open(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let com = ComMtaGuard::init();
        let mf = MfSessionGuard::startup().ok()?;
        let reader = open_source_reader(path).ok()?;
        let info = configure_video_stream(&reader)?;
        Some(Self {
            reader,
            info,
            nv12_scratch: Vec::new(),
            _mf: mf,
            _com: com,
        })
    }

    /// Seeks the persistent `IMFSourceReader` to `pts_us`, reads the first decoded video frame
    /// (skipping stream ticks and handling dynamic media-type updates), and downscales it into a
    /// premultiplied BGRA [`ThumbnailImage`].
    pub(crate) fn decode_at(
        &mut self,
        pts_us: i64,
        max_w: u32,
        max_h: u32,
        should_abort: impl Fn() -> bool,
    ) -> Option<ThumbnailImage> {
        if should_abort() {
            return None;
        }
        let ticks = pts_us.max(0).saturating_mul(10);
        let pos_var = PROPVARIANT::from(ticks);
        // SAFETY: Seeks persistent `IMFSourceReader` to requested thumbnail timestamp.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &pos_var) }.ok()?;

        for _ in 0..MAX_MF_THUMBNAIL_READS {
            if should_abort() {
                return None;
            }
            let mut flags = 0u32;
            let mut timestamp_100ns = 0i64;
            let mut sample_opt: Option<IMFSample> = None;
            // SAFETY: Reads next decoded NV12 video sample from the persistent reader.
            unsafe {
                self.reader.ReadSample(
                    STREAM_VIDEO,
                    0,
                    None,
                    Some(&raw mut flags),
                    Some(&raw mut timestamp_100ns),
                    Some(&raw mut sample_opt),
                )
            }
            .ok()?;

            if (flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0
                && let Ok(mt) = unsafe { self.reader.GetCurrentMediaType(STREAM_VIDEO) }
                && let Some(updated) = read_video_info(&mt)
            {
                self.info = updated;
            }
            if (flags & MF_SOURCE_READERF_ERROR.0 as u32) != 0
                || (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0
            {
                return None;
            }
            if (flags & MF_SOURCE_READERF_STREAMTICK.0 as u32) != 0 {
                continue;
            }
            let Some(sample) = sample_opt else {
                continue;
            };
            let (stride, y_bytes) = extract_nv12_into(&sample, &self.info, &mut self.nv12_scratch)?;
            let surface = crate::media::video_pipeline::VideoFrameSurface::SoftwarePlanes {
                plane0: &self.nv12_scratch[..y_bytes],
                stride0: stride,
                plane1: Some(&self.nv12_scratch[y_bytes..]),
                stride1: stride,
                plane2: None,
                stride2: 0,
                width: self.info.width,
                height: self.info.height,
                format: PixelFormat::Nv12,
            };
            let actual_pts_us = if timestamp_100ns >= 0 {
                timestamp_100ns / 10
            } else {
                pts_us.max(0)
            };
            return crate::media::thumbnail_worker::downscale_surface_to_thumbnail(
                &surface,
                self.info.color,
                actual_pts_us,
                max_w,
                max_h,
            );
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_smaller_than_its_file_says_is_refused() {
        // Two by two, with two bytes between the rows: brightness, brightness, colour.
        let raw = [1, 2, 0, 0, 3, 4, 0, 0, 5, 6];
        let mut out = Vec::new();
        assert_eq!(
            copy_nv12_rows(&raw, 0, 4, (2, 2, 2), &mut out),
            Some((2, 4))
        );
        assert_eq!(out, [1, 2, 3, 4, 5, 6]);
        // From the last row back to the first.
        assert_eq!(
            copy_nv12_rows(&raw, 8, -4, (2, 2, 2), &mut out),
            Some((2, 4))
        );
        assert_eq!(out, [5, 6, 3, 4, 1, 2]);
        for (first, pitch, size) in [
            (1, 4, (2, 2, 2)),
            (0, 4, (2, 4, 4)),
            (0, 1, (2, 2, 2)),
            (4, -4, (2, 2, 2)),
            (0, 4, (2, 2, 3)),
            (0, 4, (u32::MAX, u32::MAX, u32::MAX)),
        ] {
            assert_eq!(
                copy_nv12_rows(&raw, first, pitch, size, &mut out),
                None,
                "{size:?}"
            );
        }
    }

    #[test]
    fn the_rows_a_decoder_adds_below_the_picture_are_left_out() {
        // Two rows are seen and a third is not; the colour comes after all three.
        let raw = [1, 1, 2, 2, 9, 9, 5, 6];
        let mut out = Vec::new();
        assert_eq!(
            copy_nv12_rows(&raw, 0, 2, (2, 2, 3), &mut out),
            Some((2, 4))
        );
        assert_eq!(out, [1, 1, 2, 2, 5, 6]);

        let whole = (1920, 1088);
        assert_eq!(shown_within(whole, (0, 0), (1920, 1080)), (1920, 1080));
        for (offset, shown) in [
            ((0, 4), (1920, 1080)),
            ((0, 0), (0, 0)),
            ((0, 0), (1920, 1090)),
            ((0, 0), (-1, 8)),
        ] {
            assert_eq!(shown_within(whole, offset, shown), whole);
        }
    }

    #[test]
    fn sound_that_does_not_fit_is_kept_for_later_without_waiting() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut producer, _consumer, _shared) =
            crate::media::audio_ring::audio_ring_channel(format, 100);
        let channels = 2;
        let room = producer.available_frames();
        let mut carry = AudioCarry::default();
        carry.fill(&vec![0.5; (room + 10) * channels], 0, channels, 48_000);
        carry.push(&mut producer, channels);
        assert!(!carry.is_empty());
        carry.push(&mut producer, channels);
        assert!(!carry.is_empty(), "the ring is still full");
        carry.clear();
        assert!(carry.is_empty());
    }

    #[test]
    fn a_wake_that_comes_before_the_sleep_is_not_lost() {
        let control = MfControl::new(PlaybackSpeed::NORMAL, 1.0, None);
        control.stop.store(true, Ordering::Release);
        control.wake();
        control.sleep(None, false);
    }

    #[test]
    fn mf_color_mapping_selects_bt601_bt709_bt2020_and_range() {
        let sd = map_mf_color_descriptor(None, None, None, None, 640, 480);
        assert_eq!(sd.space, ColorSpace::Bt601);
        assert_eq!(sd.range, ColorRange::Limited);

        let hd = map_mf_color_descriptor(None, None, None, None, 1920, 1080);
        assert_eq!(hd.space, ColorSpace::Bt709);
        assert_eq!(hd.primaries, ColorPrimaries::Bt709);

        let hdr = map_mf_color_descriptor(Some(4), Some(9), Some(15), Some(1), 3840, 2160);
        assert_eq!(hdr.space, ColorSpace::Bt2020Ncl);
        assert_eq!(hdr.primaries, ColorPrimaries::Bt2020);
        assert_eq!(hdr.transfer, ColorTransfer::Smpte2084Pq);
        assert_eq!(hdr.range, ColorRange::Full);
    }

    #[test]
    fn mf_backend_starts_idle_and_reports_missing_file() {
        let mut backend = MediaFoundationBackend::new();
        let missing =
            std::env::temp_dir().join(format!("mako-mf-missing-{}.mp4", std::process::id()));
        backend.open(&missing, SeekGeneration::new(1), &DecodeLimits::default());
        let mut events = Vec::new();
        backend.poll_events(&mut events);
        assert!(matches!(
            events.first(),
            Some(BackendEvent::Error {
                error: MediaError::NotFound { .. },
                ..
            })
        ));
    }

    #[test]
    fn mf_backend_opens_and_decodes_real_wav_audio_end_to_end() {
        let dir = std::env::temp_dir().join(format!("mako-mf-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("tone.wav");

        // Build a valid 0.2 s 48 kHz stereo 16-bit PCM WAV file in pure Rust.
        let sample_rate = 48_000u32;
        let channels = 2u16;
        let num_frames = 9_600usize;
        let data_bytes = (num_frames * channels as usize * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..num_frames {
            let phase = (i as f32 * 440.0 * std::f32::consts::TAU) / sample_rate as f32;
            let sample = (phase.sin() * 12_000.0) as i16;
            wav.extend_from_slice(&sample.to_le_bytes());
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(&wav_path, &wav).expect("write temp wav");

        let fmt = AudioFormat {
            sample_rate,
            channels,
        };
        let (prod, mut cons, _shared) =
            crate::media::audio_ring_channel(fmt, crate::media::DEFAULT_RING_CAPACITY_MS);
        let mut backend = MediaFoundationBackend::new();
        backend.set_audio_producer(prod, fmt);
        backend.open(&wav_path, SeekGeneration::new(1), &DecodeLimits::default());

        // It ends with the sound. The limit is for a computer that takes seconds to load Media
        // Foundation for the first time.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut opened = false;
        let mut eos = false;
        let mut decoded_frames = 0usize;
        let mut drain_buf = vec![0.0f32; 2048];
        while std::time::Instant::now() < deadline && !eos {
            let mut evs = Vec::new();
            backend.poll_events(&mut evs);
            for ev in evs {
                match ev {
                    BackendEvent::Opened(res) => {
                        assert!(res.metadata.has_audio);
                        assert!(!res.metadata.has_video);
                        opened = true;
                        backend.play();
                    }
                    BackendEvent::EndOfStream { .. } => {
                        eos = true;
                    }
                    BackendEvent::Error { error, .. } => {
                        panic!("unexpected MF error: {error:?}");
                    }
                    _ => {}
                }
            }
            let read_frames = cons.read_into_interleaved(&mut drain_buf);
            decoded_frames += read_frames;
            if read_frames == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        backend.close();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(opened, "Media Foundation backend must emit Opened for WAV");
        assert!(
            decoded_frames > 1_000,
            "expected decoded PCM frames from WAV, got {decoded_frames}"
        );
        assert!(eos, "Media Foundation backend must emit EndOfStream");
    }

    #[test]
    fn mf_thumbnail_reader_returns_none_for_audio_only_and_missing_files() {
        let missing =
            std::env::temp_dir().join(format!("mako-mf-thumb-missing-{}.mp4", std::process::id()));
        assert!(MfThumbnailReader::open(&missing).is_none());

        let dir = std::env::temp_dir().join(format!("mako-mf-thumb-audio-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("audio_only.wav");
        let sample_rate = 48_000u32;
        let channels = 2u16;
        let num_frames = 2_400usize;
        let data_bytes = (num_frames * channels as usize * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        wav.resize(44 + data_bytes as usize, 0);
        std::fs::write(&wav_path, &wav).expect("write audio-only wav");

        assert!(
            MfThumbnailReader::open(&wav_path).is_none(),
            "audio-only WAV must immediately return None without opening a video thumbnail reader"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
