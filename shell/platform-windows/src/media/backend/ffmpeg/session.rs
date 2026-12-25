//! Multi-threaded FFmpeg playback session implementing [`media_core::MediaBackend`].
//!
//! Orchestrates:
//! - A demuxer thread reading container packets into bounded generation-tagged queues.
//! - A dedicated video decode worker (`D3D11VA` zero-copy with automatic per-stream software
//!   fallback) feeding a bounded [`DecodedVideoFrame`] queue sized safely for D3D11VA DPB pools.
//! - A dedicated audio decode worker feeding [`crate::media::AudioDspPipeline`] and the lock-free
//!   [`crate::media::AudioRingProducer`] for WASAPI playback.
//!
//! # 0% CPU at Idle & Pause
//! - Before [`MediaBackend::open`] and after [`MediaBackend::close`], zero worker threads exist.
//! - While paused (once any post-seek preview frame is decoded), every worker blocks on a
//!   `Condvar` with zero polling and zero disk/GPU activity.
//! - On [`MediaBackend::seek`] or [`MediaBackend::close`], generation counters advance
//!   immediately and all bounded queues flush/unblock so stale frames and packets are discarded.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use media_core::{
    AudioFormat, BackendEvent, DecodeLimits, DecoderMode, MediaBackend, MediaError,
    MediaOpenResult, PlaybackSpeed, SeekGeneration, SubtitleFormat, TrackId, VideoFrameMeta,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::audio_decoder::AudioDecoder;
use super::demuxer::{
    AUDIO_PACKET_QUEUE_CAPACITY, BoundedPacketQueue, Demuxer, QueuePopResult, QueuePushStatus,
    VIDEO_PACKET_QUEUE_CAPACITY,
};
use super::ffi::{AV_NOPTS_VALUE, AVCodecParameters, AVRational, FfmpegApi};
use super::video_decoder::{DecodedVideoFrame, VideoDecoder, VideoStreamConfig};
use super::wrappers::{AvPacket, rescale_to_us};
use crate::media::audio_ring::{AudioClockShared, AudioRingProducer};

/// Bounded decoded video frame queue capacity.
///
/// Kept small (4 frames) so `D3D11VA` decode pools (typically ~16-20 surfaces) never starve for
/// reference frames while still absorbing vblank presentation jitter.
pub(crate) const DECODED_VIDEO_QUEUE_CAPACITY: usize = 4;

/// Upper bound on pre-roll frames skipped after a keyframe seek to reach the exact target PTS.
const MAX_SEEK_PREROLL_FRAMES: usize = 240;

/// Step-back distance in microseconds used to locate the preceding keyframe for backward frame
/// stepping while paused.
const BACKWARD_STEP_SEEK_BACK_US: i64 = 500_000;

/// Default PCM format used if audio decoding runs before a custom WASAPI format is attached.
const DEFAULT_AUDIO_FORMAT: AudioFormat = AudioFormat {
    sample_rate: 48_000,
    channels: 2,
};

/// `Send + Sync` wrapper around Mako's multithread-protected video `ID3D11Device`.
#[derive(Clone)]
struct SendD3d11Device(ID3D11Device);

// SAFETY: `Gpu::alone_video()` enables `ID3D10Multithread::SetMultithreadProtected(true)` on this
// device; D3D11VA decoding and presentation synchronize internally via D3D11 device locks.
unsafe impl Send for SendD3d11Device {}
// SAFETY: Same multithread-protected COM device contract.
unsafe impl Sync for SendD3d11Device {}

/// Stream parameters passed from the demuxer thread to the audio decode worker.
///
/// Lifetime safety: both worker threads are spawned inside `std::thread::scope` inside
/// `session_worker_main` and joined before `Demuxer` (which owns `codecpar`) is dropped.
#[derive(Clone, Copy)]
struct AudioStreamSpec {
    codecpar: *const AVCodecParameters,
    time_base: AVRational,
}

// SAFETY: Read-only pointer into `Demuxer`'s `FormatContext`, which strictly outlives the scoped
// audio decode worker thread.
unsafe impl Send for AudioStreamSpec {}

/// Serialized items delivered from the demuxer to the video decode worker.
enum VideoQueueItem {
    Packet(AvPacket),
    FlushCodec {
        seek_target_us: Option<i64>,
        /// For backward frame stepping: deliver the last frame with `pts_us < stop_before_pts_us`.
        backward_before_pts_us: Option<i64>,
    },
}

/// Serialized items delivered from the demuxer to the audio decode worker.
enum AudioQueueItem {
    Packet(AvPacket),
    FlushCodec { seek_target_us: Option<i64> },
    SwitchStream(Option<AudioStreamSpec>),
}

/// Maximum queued embedded subtitle messages before dropping oldest (never blocks A/V demux).
const MAX_SUBTITLE_MESSAGES: usize = 256;
/// Fallback subtitle packet duration (3 seconds) when a container omits packet duration.
const DEFAULT_SUBTITLE_DURATION_US: i64 = 3_000_000;

/// Optional host callback invoked when a new [`BackendEvent`] or decoded video frame is available
/// (for waking a Win32 UI message loop without polling).
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// Demuxed embedded subtitle lifecycle and packet payload forwarded to [`crate::media::SubtitleEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbeddedSubtitleMessage {
    StreamConfigured {
        track_id: TrackId,
        format: SubtitleFormat,
        extradata: Vec<u8>,
    },
    Packet {
        track_id: TrackId,
        format: SubtitleFormat,
        start_us: i64,
        duration_us: i64,
        payload: Vec<u8>,
        generation: SeekGeneration,
    },
    Flush {
        generation: SeekGeneration,
    },
}

struct PendingState {
    pending_seek: Option<(i64, SeekGeneration)>,
    need_seek_frame: bool,
    step_forward_remaining: u32,
    step_backward_remaining: u32,
    audio_track_change: Option<Option<TrackId>>,
    subtitle_track: Option<TrackId>,
    subtitle_track_dirty: bool,
    pending_audio_output: Option<Option<(AudioRingProducer, AudioFormat)>>,
    eos_gen: SeekGeneration,
    video_eos_done: bool,
    audio_eos_done: bool,
    eos_emitted: bool,
}

/// Shared state coordinating the host thread and active session worker threads.
struct SessionControl {
    generation: AtomicU64,
    playing: AtomicBool,
    shutdown: AtomicBool,
    has_audio_output: AtomicBool,
    speed_bits: AtomicU32,
    drift_bits: AtomicU64,
    last_video_pts_us: AtomicI64,
    pending: Mutex<PendingState>,
    wake_cv: Condvar,
    events: Mutex<VecDeque<BackendEvent>>,
    subtitle_messages: Mutex<VecDeque<EmbeddedSubtitleMessage>>,
    audio_clock: Mutex<Option<Arc<AudioClockShared>>>,
    event_waker: Option<WakeCallback>,
}

impl SessionControl {
    fn new(
        initial_gen: SeekGeneration,
        speed: PlaybackSpeed,
        drift_ratio: f64,
        audio_output: Option<(AudioRingProducer, AudioFormat)>,
        subtitle_track: Option<TrackId>,
        event_waker: Option<WakeCallback>,
    ) -> Self {
        let has_audio_output = audio_output.is_some();
        let clock = audio_output
            .as_ref()
            .map(|(prod, _)| Arc::clone(prod.shared()));
        Self {
            generation: AtomicU64::new(initial_gen.as_u64()),
            playing: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            has_audio_output: AtomicBool::new(has_audio_output),
            speed_bits: AtomicU32::new(speed.as_f32().to_bits()),
            drift_bits: AtomicU64::new(drift_ratio.to_bits()),
            last_video_pts_us: AtomicI64::new(0),
            pending: Mutex::new(PendingState {
                pending_seek: None,
                need_seek_frame: true,
                step_forward_remaining: 0,
                step_backward_remaining: 0,
                audio_track_change: None,
                subtitle_track,
                subtitle_track_dirty: subtitle_track.is_some(),
                pending_audio_output: audio_output.map(Some),
                eos_gen: initial_gen,
                video_eos_done: false,
                audio_eos_done: false,
                eos_emitted: false,
            }),
            wake_cv: Condvar::new(),
            events: Mutex::new(VecDeque::new()),
            subtitle_messages: Mutex::new(VecDeque::new()),
            audio_clock: Mutex::new(clock),
            event_waker,
        }
    }

    fn current_generation(&self) -> SeekGeneration {
        SeekGeneration::new(self.generation.load(Ordering::Acquire))
    }

    fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    fn speed(&self) -> PlaybackSpeed {
        PlaybackSpeed::new(f32::from_bits(self.speed_bits.load(Ordering::Acquire)))
    }

    fn drift_ratio(&self) -> f64 {
        f64::from_bits(self.drift_bits.load(Ordering::Acquire))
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

    fn drain_events(&self, out: &mut Vec<BackendEvent>) {
        let mut queue = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        out.extend(queue.drain(..));
    }

    fn push_subtitle_message(&self, msg: EmbeddedSubtitleMessage) {
        let mut queue = self
            .subtitle_messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.len() >= MAX_SUBTITLE_MESSAGES {
            queue.pop_front();
        }
        queue.push_back(msg);
    }

    fn drain_subtitle_messages(&self, out: &mut Vec<EmbeddedSubtitleMessage>) {
        let mut queue = self
            .subtitle_messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        out.extend(queue.drain(..));
    }

    fn flush_audio_ring(&self) {
        if let Some(shared) = self
            .audio_clock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            shared.request_flush();
        }
    }

    fn wake_all(&self) {
        self.wake_cv.notify_all();
    }

    fn mark_stream_eos(&self, generation: SeekGeneration, is_video: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if !generation.is_current(pending.eos_gen) {
            return;
        }
        if is_video {
            pending.video_eos_done = true;
        } else {
            pending.audio_eos_done = true;
        }
        let should_emit = pending.video_eos_done && pending.audio_eos_done && !pending.eos_emitted;
        if should_emit {
            pending.eos_emitted = true;
        }
        drop(pending);
        if should_emit && generation.is_current(self.current_generation()) {
            self.push_event(BackendEvent::EndOfStream { generation });
        }
    }
}

/// Live worker pipeline owned by [`FfmpegMediaBackend`] between `open()` and `close()`.
struct ActiveSession {
    control: Arc<SessionControl>,
    video_pkt_queue: Arc<BoundedPacketQueue<VideoQueueItem>>,
    audio_pkt_queue: Arc<BoundedPacketQueue<AudioQueueItem>>,
    decoded_video_queue: Arc<BoundedPacketQueue<DecodedVideoFrame>>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveSession {
    fn shutdown(mut self) {
        self.control.shutdown.store(true, Ordering::Release);
        self.control.flush_audio_ring();
        self.video_pkt_queue.close();
        self.audio_pkt_queue.close();
        self.decoded_video_queue.close();
        self.control.wake_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Production FFmpeg 8.x + `D3D11VA` implementation of [`media_core::MediaBackend`].
pub struct FfmpegMediaBackend {
    d3d11_device: Option<SendD3d11Device>,
    event_waker: Option<WakeCallback>,
    staged_events: VecDeque<BackendEvent>,
    staged_audio_output: Option<(AudioRingProducer, AudioFormat)>,
    speed: PlaybackSpeed,
    drift_ratio: f64,
    active_generation: SeekGeneration,
    selected_subtitle: Option<TrackId>,
    active: Option<ActiveSession>,
}

impl Default for FfmpegMediaBackend {
    fn default() -> Self {
        Self::new(None)
    }
}

impl FfmpegMediaBackend {
    /// Creates an idle backend with zero background threads and zero FFmpeg DLLs loaded.
    ///
    /// Pass `Some(device)` from `Gpu::alone_video()` to enable zero-copy `D3D11VA` decoding, or
    /// `None` for software-only decoding (e.g. audio-only playback or headless tests).
    pub fn new(d3d11_device: Option<ID3D11Device>) -> Self {
        Self {
            d3d11_device: d3d11_device.map(SendD3d11Device),
            event_waker: None,
            staged_events: VecDeque::new(),
            staged_audio_output: None,
            speed: PlaybackSpeed::NORMAL,
            drift_ratio: 1.0,
            active_generation: SeekGeneration::INITIAL,
            selected_subtitle: None,
            active: None,
        }
    }

    /// Registers an optional wakeup callback fired whenever a new [`BackendEvent`] or decoded
    /// video frame arrives.
    pub fn with_event_waker(mut self, waker: WakeCallback) -> Self {
        self.event_waker = Some(waker);
        self
    }

    /// Updates the D3D11 device shared with `D3D11VA` hardware decoding for subsequent [`Self::open`]
    /// calls, allowing callers to allocate or release the video GPU device lazily.
    pub fn set_d3d11_device(&mut self, d3d11_device: Option<ID3D11Device>) {
        self.d3d11_device = d3d11_device.map(SendD3d11Device);
    }

    /// Attaches (or hot-swaps) the lock-free [`AudioRingProducer`] that receives decoded PCM.
    ///
    /// Can be called either before [`MediaBackend::open`] or after receiving
    /// [`BackendEvent::Opened`] once [`crate::media::WasapiAudioSink::configure`] has run.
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
            active.control.wake_all();
        } else {
            self.staged_audio_output = Some((producer, format));
        }
    }

    /// Detaches the active [`AudioRingProducer`], silencing audio decoding cleanly.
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
            active.control.wake_all();
        }
    }

    /// Updates the micro-drift resampling ratio (`1.0` = nominal) on the audio DSP pipeline.
    pub fn set_drift_ratio(&mut self, relative_ratio: f64) {
        let ratio = if relative_ratio.is_finite() {
            relative_ratio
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

    /// Non-blocking peek at the next decoded video frame's metadata for [`media_core::FrameScheduler`].
    pub fn peek_video_frame_meta(&self) -> Option<VideoFrameMeta> {
        let active = self.active.as_ref()?;
        active.decoded_video_queue.peek_with(|frame, _| frame.meta)
    }

    /// Non-blocking pop of the next decoded video frame ready for [`crate::media::VideoPresenter`].
    pub fn pop_video_frame(&self) -> Option<DecodedVideoFrame> {
        let active = self.active.as_ref()?;
        active.decoded_video_queue.try_pop().map(|(frame, _)| frame)
    }

    /// Number of decoded video frames currently buffered ahead of presentation.
    pub fn buffered_video_frames(&self) -> usize {
        self.active
            .as_ref()
            .map_or(0, |a| a.decoded_video_queue.len())
    }

    /// Returns whether an active session pipeline is currently open.
    pub const fn is_open(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the active [`SeekGeneration`] tracked by this backend.
    pub const fn active_generation(&self) -> SeekGeneration {
        self.active_generation
    }

    /// Returns the currently selected subtitle track ID (forwarded to PR 5 subtitle rendering).
    pub const fn selected_subtitle_track(&self) -> Option<TrackId> {
        self.selected_subtitle
    }

    /// Drains demuxed embedded subtitle configuration, flush, and packet payloads for
    /// [`crate::media::SubtitleEngine::apply_embedded_message`].
    pub fn drain_subtitle_messages(&mut self, out: &mut Vec<EmbeddedSubtitleMessage>) {
        if let Some(active) = &self.active {
            active.control.drain_subtitle_messages(out);
        }
    }
}

impl MediaBackend for FfmpegMediaBackend {
    fn open(&mut self, source: &Path, generation: SeekGeneration, limits: &DecodeLimits) {
        self.close();
        self.active_generation = generation;

        let staged_audio = self.staged_audio_output.take();
        let control = Arc::new(SessionControl::new(
            generation,
            self.speed,
            self.drift_ratio,
            staged_audio,
            self.selected_subtitle,
            self.event_waker.clone(),
        ));
        let video_pkt_queue = Arc::new(BoundedPacketQueue::new(
            VIDEO_PACKET_QUEUE_CAPACITY,
            generation,
        ));
        let audio_pkt_queue = Arc::new(BoundedPacketQueue::new(
            AUDIO_PACKET_QUEUE_CAPACITY,
            generation,
        ));
        let decoded_video_queue = Arc::new(BoundedPacketQueue::new(
            DECODED_VIDEO_QUEUE_CAPACITY,
            generation,
        ));

        let path = source.to_path_buf();
        let limits = *limits;
        let device = self.d3d11_device.clone();

        let thread_control = Arc::clone(&control);
        let thread_vpq = Arc::clone(&video_pkt_queue);
        let thread_apq = Arc::clone(&audio_pkt_queue);
        let thread_dvq = Arc::clone(&decoded_video_queue);

        match thread::Builder::new()
            .name("mako-media-demux".into())
            .spawn(move || {
                session_worker_main(
                    path,
                    generation,
                    limits,
                    device,
                    thread_control,
                    thread_vpq,
                    thread_apq,
                    thread_dvq,
                );
            }) {
            Ok(handle) => {
                self.active = Some(ActiveSession {
                    control,
                    video_pkt_queue,
                    audio_pkt_queue,
                    decoded_video_queue,
                    thread: Some(handle),
                });
            }
            Err(err) => {
                self.staged_events.push_back(BackendEvent::Error {
                    generation,
                    error: MediaError::OpenFailed {
                        detail: format!("failed to spawn media demux thread: {err}"),
                    },
                });
            }
        }
    }

    fn close(&mut self) {
        if let Some(active) = self.active.take() {
            active.shutdown();
        }
        self.staged_events.clear();
    }

    fn play(&mut self) {
        if let Some(active) = &self.active {
            active.control.playing.store(true, Ordering::Release);
            active.control.wake_all();
        }
    }

    fn pause(&mut self) {
        if let Some(active) = &self.active {
            active.control.playing.store(false, Ordering::Release);
            active.control.wake_all();
        }
    }

    fn seek(&mut self, target_us: i64, generation: SeekGeneration) {
        self.active_generation = generation;
        if let Some(active) = &self.active {
            active
                .control
                .generation
                .store(generation.as_u64(), Ordering::Release);
            active.video_pkt_queue.flush(generation);
            active.audio_pkt_queue.flush(generation);
            active.decoded_video_queue.flush(generation);
            active.control.flush_audio_ring();
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.pending_seek = Some((target_us.max(0), generation));
                pending.need_seek_frame = true;
                pending.step_forward_remaining = 0;
                pending.step_backward_remaining = 0;
            }
            active.control.wake_all();
        }
    }

    fn step_frame(&mut self, forward: bool) {
        if let Some(active) = &self.active {
            active.control.playing.store(false, Ordering::Release);
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if forward {
                    pending.step_forward_remaining =
                        pending.step_forward_remaining.saturating_add(1);
                } else {
                    pending.step_backward_remaining =
                        pending.step_backward_remaining.saturating_add(1);
                }
            }
            active.control.wake_all();
        }
    }

    fn set_speed(&mut self, speed: PlaybackSpeed) {
        self.speed = speed;
        if let Some(active) = &self.active {
            active
                .control
                .speed_bits
                .store(speed.as_f32().to_bits(), Ordering::Release);
        }
    }

    fn select_audio_track(&mut self, track: Option<TrackId>) {
        if let Some(active) = &self.active {
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.audio_track_change = Some(track);
            }
            active.control.wake_all();
        }
    }

    fn select_subtitle_track(&mut self, track: Option<TrackId>) {
        self.selected_subtitle = track;
        if let Some(active) = &self.active {
            {
                let mut pending = active
                    .control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                pending.subtitle_track = track;
                pending.subtitle_track_dirty = true;
            }
            active.control.wake_all();
        }
    }

    fn poll_events(&mut self, out: &mut Vec<BackendEvent>) {
        out.extend(self.staged_events.drain(..));
        if let Some(active) = &self.active {
            active.control.drain_events(out);
        }
    }
}

impl Drop for FfmpegMediaBackend {
    fn drop(&mut self) {
        self.close();
    }
}

#[allow(clippy::too_many_arguments)]
fn session_worker_main(
    source: PathBuf,
    open_generation: SeekGeneration,
    limits: DecodeLimits,
    d3d11_device: Option<SendD3d11Device>,
    control: Arc<SessionControl>,
    video_pkt_queue: Arc<BoundedPacketQueue<VideoQueueItem>>,
    audio_pkt_queue: Arc<BoundedPacketQueue<AudioQueueItem>>,
    decoded_video_queue: Arc<BoundedPacketQueue<DecodedVideoFrame>>,
) {
    if !limits.allow_network && !source.exists() {
        control.push_event(BackendEvent::Error {
            generation: open_generation,
            error: MediaError::NotFound {
                path: source.display().to_string(),
            },
        });
        return;
    }

    let api = match FfmpegApi::load() {
        Ok(api) => api,
        Err(error) => {
            control.push_event(BackendEvent::Error {
                generation: open_generation,
                error,
            });
            return;
        }
    };

    let mut demuxer = match Demuxer::open(Arc::clone(&api), &source, &limits) {
        Ok(demuxer) => demuxer,
        Err(error) => {
            control.push_event(BackendEvent::Error {
                generation: open_generation,
                error,
            });
            return;
        }
    };

    let selection = demuxer.tracks().choose_initial_selection(None, None, false);
    let active_video_stream = selection.video.map(|id| id.0 as usize);
    let mut active_audio_stream = selection.audio.map(|id| id.0 as usize);

    let initial_video_decoder = if let Some(v_idx) = active_video_stream {
        let Some(v_track) = demuxer
            .tracks()
            .video
            .iter()
            .find(|t| t.id.0 as usize == v_idx)
        else {
            control.push_event(BackendEvent::Error {
                generation: open_generation,
                error: MediaError::OpenFailed {
                    detail: "selected video track missing from inventory".into(),
                },
            });
            return;
        };
        let Some(codecpar) = demuxer.codecpar_ptr(v_idx) else {
            control.push_event(BackendEvent::Error {
                generation: open_generation,
                error: MediaError::OpenFailed {
                    detail: "video stream missing codec parameters".into(),
                },
            });
            return;
        };
        let time_base = demuxer.stream_time_base(v_idx).unwrap_or(AVRational {
            num: 1,
            den: 90_000,
        });
        let cfg = VideoStreamConfig {
            codecpar,
            time_base,
            width: v_track.width,
            height: v_track.height,
            color: v_track.color,
            limits,
        };
        match VideoDecoder::open(Arc::clone(&api), cfg, d3d11_device.as_ref().map(|d| &d.0)) {
            Ok(dec) => Some(dec),
            Err(error) => {
                control.push_event(BackendEvent::Error {
                    generation: open_generation,
                    error,
                });
                return;
            }
        }
    } else {
        None
    };

    let decoder_mode = initial_video_decoder
        .as_ref()
        .map_or(DecoderMode::SoftwareConfigured, VideoDecoder::mode);
    let video_color = active_video_stream.and_then(|v_idx| {
        demuxer
            .tracks()
            .video
            .iter()
            .find(|t| t.id.0 as usize == v_idx)
            .map(|t| t.color)
    });

    let has_video = initial_video_decoder.is_some();
    let has_audio_tracks = !demuxer.tracks().audio.is_empty();
    let initial_audio_spec = active_audio_stream.and_then(|a_idx| {
        Some(AudioStreamSpec {
            codecpar: demuxer.codecpar_ptr(a_idx)?,
            time_base: demuxer.stream_time_base(a_idx).unwrap_or(AVRational {
                num: 1,
                den: 48_000,
            }),
        })
    });

    {
        let mut pending = control
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.eos_gen = open_generation;
        pending.video_eos_done = !has_video;
        pending.audio_eos_done = initial_audio_spec.is_none();
        pending.eos_emitted = false;
        pending.need_seek_frame = has_video;
    }

    control.push_event(BackendEvent::Opened(Box::new(MediaOpenResult {
        generation: open_generation,
        metadata: demuxer.metadata().clone(),
        tracks: demuxer.tracks().clone(),
        video_color,
        decoder_mode,
    })));

    // Scoped worker threads guarantee both decoders exit and drop BEFORE `demuxer` drops,
    // ensuring every `AVCodecParameters` pointer remains strictly valid for its entire lifetime.
    thread::scope(|scope| {
        if let Some(video_decoder) = initial_video_decoder {
            let v_ctrl = Arc::clone(&control);
            let v_pq = Arc::clone(&video_pkt_queue);
            let v_dvq = Arc::clone(&decoded_video_queue);
            let _ = thread::Builder::new()
                .name("mako-media-video".into())
                .spawn_scoped(scope, move || {
                    video_worker_main(video_decoder, v_ctrl, v_pq, v_dvq);
                });
        }

        if has_audio_tracks {
            let a_api = Arc::clone(&api);
            let a_ctrl = Arc::clone(&control);
            let a_pq = Arc::clone(&audio_pkt_queue);
            let _ = thread::Builder::new()
                .name("mako-media-audio".into())
                .spawn_scoped(scope, move || {
                    audio_worker_main(a_api, initial_audio_spec, a_ctrl, a_pq);
                });
        }

        demux_loop(
            &api,
            &mut demuxer,
            active_video_stream,
            &mut active_audio_stream,
            open_generation,
            &control,
            &video_pkt_queue,
            &audio_pkt_queue,
            &decoded_video_queue,
        );

        // Unblock and join child workers cleanly before `demuxer` goes out of scope.
        control.shutdown.store(true, Ordering::Release);
        video_pkt_queue.close();
        audio_pkt_queue.close();
        decoded_video_queue.close();
        control.wake_all();
    });
}

#[allow(clippy::too_many_arguments)]
fn demux_loop(
    api: &Arc<FfmpegApi>,
    demuxer: &mut Demuxer,
    active_video_stream: Option<usize>,
    active_audio_stream: &mut Option<usize>,
    initial_generation: SeekGeneration,
    control: &Arc<SessionControl>,
    video_pkt_queue: &Arc<BoundedPacketQueue<VideoQueueItem>>,
    audio_pkt_queue: &Arc<BoundedPacketQueue<AudioQueueItem>>,
    decoded_video_queue: &Arc<BoundedPacketQueue<DecodedVideoFrame>>,
) {
    let mut active_gen = initial_generation;
    let mut demux_eof = false;
    let has_video = active_video_stream.is_some();
    let mut active_subtitle_stream: Option<(usize, TrackId, SubtitleFormat, AVRational)> = None;

    let mut packet = match AvPacket::new(Arc::clone(api)) {
        Ok(pkt) => pkt,
        Err(error) => {
            control.push_event(BackendEvent::Error {
                generation: active_gen,
                error,
            });
            return;
        }
    };

    while !control.is_shutdown() {
        // 1. Handle coalesced seek requests.
        let seek_req = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending.pending_seek.take()
        };
        if let Some((target_us, seek_gen)) = seek_req {
            active_gen = seek_gen;
            demux_eof = false;
            match demuxer.seek_us(target_us) {
                Ok(()) => {
                    video_pkt_queue.flush(seek_gen);
                    audio_pkt_queue.flush(seek_gen);
                    decoded_video_queue.flush(seek_gen);
                    control.flush_audio_ring();
                    control.push_subtitle_message(EmbeddedSubtitleMessage::Flush {
                        generation: seek_gen,
                    });
                    {
                        let mut pending = control
                            .pending
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        pending.eos_gen = seek_gen;
                        pending.video_eos_done = !has_video;
                        pending.audio_eos_done = active_audio_stream.is_none();
                        pending.eos_emitted = false;
                        if !has_video {
                            pending.need_seek_frame = false;
                        }
                    }
                    if has_video {
                        let _ = video_pkt_queue.push(
                            VideoQueueItem::FlushCodec {
                                seek_target_us: Some(target_us),
                                backward_before_pts_us: None,
                            },
                            seek_gen,
                        );
                    } else {
                        control.push_event(BackendEvent::SeekCompleted {
                            generation: seek_gen,
                            position_us: target_us,
                        });
                    }
                    if active_audio_stream.is_some() {
                        let _ = audio_pkt_queue.push(
                            AudioQueueItem::FlushCodec {
                                seek_target_us: Some(target_us),
                            },
                            seek_gen,
                        );
                    }
                    control.wake_all();
                }
                Err(error) => {
                    {
                        let mut pending = control
                            .pending
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        pending.need_seek_frame = false;
                    }
                    if seek_gen.is_current(control.current_generation()) {
                        control.push_event(BackendEvent::Error {
                            generation: seek_gen,
                            error,
                        });
                    }
                }
            }
            continue;
        }

        // 2. Handle backward single-frame step while paused.
        let do_step_backward = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if pending.step_backward_remaining > 0 && has_video {
                pending.step_backward_remaining -= 1;
                true
            } else {
                pending.step_backward_remaining = 0;
                false
            }
        };
        if do_step_backward {
            let cur_pts = control.last_video_pts_us.load(Ordering::Acquire);
            let seek_back_us = cur_pts.saturating_sub(BACKWARD_STEP_SEEK_BACK_US).max(0);
            demux_eof = false;
            if demuxer.seek_us(seek_back_us).is_ok() {
                video_pkt_queue.flush(active_gen);
                audio_pkt_queue.flush(active_gen);
                decoded_video_queue.flush(active_gen);
                control.flush_audio_ring();
                {
                    let mut pending = control
                        .pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    pending.step_forward_remaining = pending.step_forward_remaining.max(1);
                }
                let _ = video_pkt_queue.push(
                    VideoQueueItem::FlushCodec {
                        seek_target_us: None,
                        backward_before_pts_us: (cur_pts > 0).then_some(cur_pts),
                    },
                    active_gen,
                );
                if active_audio_stream.is_some() {
                    let _ = audio_pkt_queue.push(
                        AudioQueueItem::FlushCodec {
                            seek_target_us: None,
                        },
                        active_gen,
                    );
                }
                control.wake_all();
            }
            continue;
        }

        // 3. Handle dynamic audio track switching.
        let track_change = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending.audio_track_change.take()
        };
        if let Some(next_track) = track_change {
            let resolved = next_track.and_then(|id| {
                demuxer
                    .tracks()
                    .audio
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.id.0 as usize)
            });
            *active_audio_stream = resolved;
            let spec = resolved.and_then(|a_idx| {
                Some(AudioStreamSpec {
                    codecpar: demuxer.codecpar_ptr(a_idx)?,
                    time_base: demuxer.stream_time_base(a_idx).unwrap_or(AVRational {
                        num: 1,
                        den: 48_000,
                    }),
                })
            });
            audio_pkt_queue.flush(active_gen);
            control.flush_audio_ring();
            {
                let mut pending = control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if spec.is_none() {
                    pending.audio_eos_done = true;
                }
            }
            let _ = audio_pkt_queue.push(AudioQueueItem::SwitchStream(spec), active_gen);
            control.wake_all();
            continue;
        }

        // 3b. Handle dynamic embedded subtitle track selection.
        let sub_change = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if pending.subtitle_track_dirty {
                pending.subtitle_track_dirty = false;
                Some(pending.subtitle_track)
            } else {
                None
            }
        };
        if let Some(next_sub) = sub_change {
            active_subtitle_stream = next_sub.and_then(|id| {
                demuxer
                    .tracks()
                    .subtitles
                    .iter()
                    .find(|t| t.id == id && t.external_path.is_none())
                    .map(|t| {
                        let s_idx = t.id.0 as usize;
                        let tb = demuxer
                            .stream_time_base(s_idx)
                            .unwrap_or(AVRational { num: 1, den: 1_000 });
                        (s_idx, t.id, t.format, tb)
                    })
            });
            if let Some((s_idx, track_id, format, _)) = active_subtitle_stream {
                let extradata = demuxer.extradata_bytes(s_idx);
                control.push_subtitle_message(EmbeddedSubtitleMessage::StreamConfigured {
                    track_id,
                    format,
                    extradata,
                });
            }
        }

        // 4. Sleep at 0% CPU when paused (with no pending frame) or after reaching EOF.
        {
            let pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let has_audio_stream = active_audio_stream.is_some();
            let audio_ready = control.has_audio_output.load(Ordering::Acquire);
            let wants_demux = !demux_eof
                && (control.is_playing()
                    || pending.need_seek_frame
                    || pending.step_forward_remaining > 0)
                && (has_video || !has_audio_stream || audio_ready);

            if !wants_demux
                && pending.pending_seek.is_none()
                && pending.step_backward_remaining == 0
                && pending.audio_track_change.is_none()
                && !pending.subtitle_track_dirty
                && !control.is_shutdown()
            {
                let _guard = control
                    .wake_cv
                    .wait(pending)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
        }

        // 5. Read and dispatch the next container packet.
        match demuxer.read_packet(&mut packet) {
            Ok(false) => {
                demux_eof = true;
                video_pkt_queue.mark_eos(active_gen);
                audio_pkt_queue.mark_eos(active_gen);
                if !has_video {
                    control.mark_stream_eos(active_gen, true);
                }
                if active_audio_stream.is_none()
                    || !control.has_audio_output.load(Ordering::Acquire)
                {
                    control.mark_stream_eos(active_gen, false);
                }
            }
            Ok(true) => {
                let idx = packet.stream_index();
                if idx < 0 {
                    continue;
                }
                let idx_usize = idx as usize;
                if active_video_stream == Some(idx_usize) {
                    if let Ok(cloned) = packet.try_clone() {
                        match video_pkt_queue.push(VideoQueueItem::Packet(cloned), active_gen) {
                            QueuePushStatus::Pushed => {}
                            QueuePushStatus::StaleGeneration | QueuePushStatus::Closed => continue,
                        }
                    }
                } else if *active_audio_stream == Some(idx_usize)
                    && control.has_audio_output.load(Ordering::Acquire)
                {
                    // Avoid blocking a paused seek-frame fetch on an unconsumed audio queue.
                    if !control.is_playing() && audio_pkt_queue.len() >= AUDIO_PACKET_QUEUE_CAPACITY
                    {
                        continue;
                    }
                    if let Ok(cloned) = packet.try_clone() {
                        match audio_pkt_queue.push(AudioQueueItem::Packet(cloned), active_gen) {
                            QueuePushStatus::Pushed => {}
                            QueuePushStatus::StaleGeneration | QueuePushStatus::Closed => continue,
                        }
                    }
                } else if let Some((s_idx, track_id, format, tb)) = active_subtitle_stream
                    && s_idx == idx_usize
                {
                    let payload = packet.payload_bytes();
                    if !payload.is_empty() {
                        let raw_pts = if packet.pts() != AV_NOPTS_VALUE {
                            packet.pts()
                        } else {
                            packet.dts()
                        };
                        let start_us = rescale_to_us(raw_pts, tb).unwrap_or(0).max(0);
                        let duration_us = (packet.duration() > 0)
                            .then(|| rescale_to_us(packet.duration(), tb))
                            .flatten()
                            .filter(|&d| d > 0)
                            .unwrap_or(DEFAULT_SUBTITLE_DURATION_US);
                        control.push_subtitle_message(EmbeddedSubtitleMessage::Packet {
                            track_id,
                            format,
                            start_us,
                            duration_us,
                            payload: payload.to_vec(),
                            generation: active_gen,
                        });
                    }
                }
            }
            Err(error) => {
                demux_eof = true;
                if active_gen.is_current(control.current_generation()) {
                    control.push_event(BackendEvent::Error {
                        generation: active_gen,
                        error,
                    });
                }
            }
        }
    }
}

fn video_worker_main(
    mut decoder: VideoDecoder,
    control: Arc<SessionControl>,
    video_pkt_queue: Arc<BoundedPacketQueue<VideoQueueItem>>,
    decoded_video_queue: Arc<BoundedPacketQueue<DecodedVideoFrame>>,
) {
    let mut reported_mode = decoder.mode();
    let mut seek_target_us: Option<i64> = None;
    let mut backward_before_pts_us: Option<i64> = None;
    let mut preroll_skipped: usize = 0;
    let mut last_preroll_frame: Option<DecodedVideoFrame> = None;
    let mut decoded_batch: Vec<DecodedVideoFrame> = Vec::with_capacity(4);

    while !control.is_shutdown() {
        // Sleep cleanly at 0% CPU while paused with no preview or step request pending.
        {
            let pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let should_work = control.is_playing()
                || pending.need_seek_frame
                || pending.step_forward_remaining > 0;
            if !should_work && !control.is_shutdown() {
                let _guard = control
                    .wake_cv
                    .wait(pending)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
        }

        match video_pkt_queue.pop() {
            QueuePopResult::Closed => break,
            QueuePopResult::EndOfStream { generation } => {
                decoded_batch.clear();
                let _ = decoder.decode_packet(None, generation, &mut decoded_batch);
                report_mode_change(&decoder, &mut reported_mode, &control);

                for frame in decoded_batch.drain(..) {
                    deliver_video_frame(
                        frame,
                        &mut seek_target_us,
                        &mut backward_before_pts_us,
                        &mut preroll_skipped,
                        &mut last_preroll_frame,
                        &control,
                        &decoded_video_queue,
                    );
                }

                // Flush best pre-roll frame if EOF hit before exact seek target.
                if let Some(fallback_frame) = last_preroll_frame.take() {
                    seek_target_us = None;
                    backward_before_pts_us = None;
                    preroll_skipped = 0;
                    deliver_video_frame(
                        fallback_frame,
                        &mut seek_target_us,
                        &mut backward_before_pts_us,
                        &mut preroll_skipped,
                        &mut last_preroll_frame,
                        &control,
                        &decoded_video_queue,
                    );
                }

                // Clear any still-pending seek or step flags so paused state settles cleanly.
                let emit_seek_fallback = {
                    let mut pending = control
                        .pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let had_seek = pending.need_seek_frame;
                    pending.need_seek_frame = false;
                    pending.step_forward_remaining = 0;
                    had_seek
                };
                if emit_seek_fallback && generation.is_current(control.current_generation()) {
                    control.push_event(BackendEvent::SeekCompleted {
                        generation,
                        position_us: control.last_video_pts_us.load(Ordering::Acquire),
                    });
                }

                control.mark_stream_eos(generation, true);

                // Wait until a seek or shutdown invalidates this EOS generation (0% CPU).
                let mut pending = control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                while !control.is_shutdown()
                    && generation.is_current(control.current_generation())
                    && pending.pending_seek.is_none()
                    && pending.step_backward_remaining == 0
                {
                    pending = control
                        .wake_cv
                        .wait(pending)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
            QueuePopResult::Item { item, generation } => {
                if !generation.is_current(control.current_generation()) {
                    continue;
                }
                match item {
                    VideoQueueItem::FlushCodec {
                        seek_target_us: target,
                        backward_before_pts_us: back_before,
                    } => {
                        decoder.flush();
                        seek_target_us = target;
                        backward_before_pts_us = back_before;
                        preroll_skipped = 0;
                        last_preroll_frame = None;
                    }
                    VideoQueueItem::Packet(pkt) => {
                        decoded_batch.clear();
                        match decoder.decode_packet(Some(&pkt), generation, &mut decoded_batch) {
                            Ok(_) => {
                                report_mode_change(&decoder, &mut reported_mode, &control);
                                for frame in decoded_batch.drain(..) {
                                    deliver_video_frame(
                                        frame,
                                        &mut seek_target_us,
                                        &mut backward_before_pts_us,
                                        &mut preroll_skipped,
                                        &mut last_preroll_frame,
                                        &control,
                                        &decoded_video_queue,
                                    );
                                }
                            }
                            Err(error) => {
                                report_mode_change(&decoder, &mut reported_mode, &control);
                                if generation.is_current(control.current_generation()) {
                                    control.push_event(BackendEvent::Error { generation, error });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn report_mode_change(
    decoder: &VideoDecoder,
    reported_mode: &mut DecoderMode,
    control: &SessionControl,
) {
    let mode = decoder.mode();
    if mode != *reported_mode {
        *reported_mode = mode;
        control.push_event(BackendEvent::DecoderModeChanged(mode));
    }
}

#[allow(clippy::too_many_arguments)]
fn deliver_video_frame(
    frame: DecodedVideoFrame,
    seek_target_us: &mut Option<i64>,
    backward_before_pts_us: &mut Option<i64>,
    preroll_skipped: &mut usize,
    last_preroll_frame: &mut Option<DecodedVideoFrame>,
    control: &SessionControl,
    decoded_video_queue: &BoundedPacketQueue<DecodedVideoFrame>,
) {
    let generation = frame.meta.generation;
    if !generation.is_current(control.current_generation()) {
        return;
    }

    // Backward frame stepping: collect frames strictly earlier than `stop_before` and emit the
    // last one as soon as we reach or pass `stop_before`.
    if let Some(stop_before) = *backward_before_pts_us {
        if frame.meta.pts_us < stop_before && *preroll_skipped < MAX_SEEK_PREROLL_FRAMES {
            *preroll_skipped += 1;
            *last_preroll_frame = Some(frame);
            return;
        }
        *backward_before_pts_us = None;
        *preroll_skipped = 0;
        let chosen = last_preroll_frame.take().unwrap_or(frame);
        emit_single_video_frame(chosen, control, decoded_video_queue);
        return;
    }

    // Frame-accurate seek pre-roll: drop intermediate frames between keyframe and `target_us`.
    if let Some(target) = *seek_target_us {
        if frame.meta.pts_us < target && *preroll_skipped < MAX_SEEK_PREROLL_FRAMES {
            *preroll_skipped += 1;
            *last_preroll_frame = Some(frame);
            return;
        }
        *seek_target_us = None;
        *preroll_skipped = 0;
        *last_preroll_frame = None;
    }

    emit_single_video_frame(frame, control, decoded_video_queue);
}

fn emit_single_video_frame(
    frame: DecodedVideoFrame,
    control: &SessionControl,
    decoded_video_queue: &BoundedPacketQueue<DecodedVideoFrame>,
) {
    let generation = frame.meta.generation;
    let pts_us = frame.meta.pts_us;

    if decoded_video_queue.push(frame, generation) != QueuePushStatus::Pushed {
        return;
    }
    control.last_video_pts_us.store(pts_us, Ordering::Release);

    let (completed_seek, completed_step) = {
        let mut pending = control
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let completed_seek = if pending.need_seek_frame {
            pending.need_seek_frame = false;
            true
        } else {
            false
        };
        let completed_step = if pending.step_forward_remaining > 0 {
            pending.step_forward_remaining -= 1;
            true
        } else {
            false
        };
        (completed_seek, completed_step)
    };

    if completed_seek {
        control.push_event(BackendEvent::SeekCompleted {
            generation,
            position_us: pts_us,
        });
    } else if completed_step {
        control.push_event(BackendEvent::PositionUpdated {
            generation,
            position_us: pts_us,
        });
    } else if let Some(waker) = &control.event_waker {
        waker();
    }
}

fn audio_worker_main(
    api: Arc<FfmpegApi>,
    initial_spec: Option<AudioStreamSpec>,
    control: Arc<SessionControl>,
    audio_pkt_queue: Arc<BoundedPacketQueue<AudioQueueItem>>,
) {
    let mut current_spec = initial_spec;
    let mut output_format = DEFAULT_AUDIO_FORMAT;
    let mut producer: Option<AudioRingProducer> = None;
    let mut decoder: Option<AudioDecoder> = None;

    let reopen_decoder = |spec: Option<AudioStreamSpec>,
                          fmt: AudioFormat,
                          api: &Arc<FfmpegApi>|
     -> Option<AudioDecoder> {
        let spec = spec?;
        AudioDecoder::open(Arc::clone(api), spec.codecpar, spec.time_base, fmt).ok()
    };

    while !control.is_shutdown() {
        // Apply any hot-swapped audio ring producer from the host.
        let pending_output = {
            let mut pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pending.pending_audio_output.take()
        };
        if let Some(next_output) = pending_output {
            match next_output {
                Some((new_prod, new_fmt)) => {
                    let format_changed = new_fmt != output_format;
                    output_format = new_fmt;
                    producer = Some(new_prod);
                    if decoder.is_none() || format_changed {
                        decoder = reopen_decoder(current_spec, output_format, &api);
                    }
                }
                None => {
                    producer = None;
                }
            }
        }

        // Sleep cleanly at 0% CPU while paused or before an audio ring output is attached.
        if !control.is_playing() || producer.is_none() {
            let pending = control
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !control.is_shutdown()
                && pending.pending_audio_output.is_none()
                && (!control.is_playing() || producer.is_none())
            {
                let _guard = control
                    .wake_cv
                    .wait(pending)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
        }

        if decoder.is_none() && current_spec.is_some() {
            decoder = reopen_decoder(current_spec, output_format, &api);
        }

        match audio_pkt_queue.pop() {
            QueuePopResult::Closed => break,
            QueuePopResult::EndOfStream { generation } => {
                if let (Some(dec), Some(prod)) = (decoder.as_mut(), producer.as_mut()) {
                    dec.set_speed(control.speed());
                    dec.set_drift_ratio(control.drift_ratio());
                    let _ = dec.decode_packet(None, prod, generation, || {
                        control.is_shutdown()
                            || !control.is_playing()
                            || !generation.is_current(control.current_generation())
                    });
                }
                control.mark_stream_eos(generation, false);

                let mut pending = control
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                while !control.is_shutdown()
                    && generation.is_current(control.current_generation())
                    && pending.pending_seek.is_none()
                    && pending.audio_track_change.is_none()
                {
                    pending = control
                        .wake_cv
                        .wait(pending)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
            QueuePopResult::Item { item, generation } => {
                if !generation.is_current(control.current_generation()) {
                    continue;
                }
                match item {
                    AudioQueueItem::FlushCodec { seek_target_us } => {
                        if let Some(dec) = decoder.as_mut() {
                            dec.flush(seek_target_us);
                        }
                        if let Some(prod) = producer.as_ref() {
                            prod.request_flush();
                        }
                    }
                    AudioQueueItem::SwitchStream(next_spec) => {
                        current_spec = next_spec;
                        decoder = reopen_decoder(current_spec, output_format, &api);
                        if let Some(prod) = producer.as_ref() {
                            prod.request_flush();
                        }
                    }
                    AudioQueueItem::Packet(pkt) => {
                        let (Some(dec), Some(prod)) = (decoder.as_mut(), producer.as_mut()) else {
                            continue;
                        };
                        dec.set_speed(control.speed());
                        dec.set_drift_ratio(control.drift_ratio());
                        if let Err(error) = dec.decode_packet(Some(&pkt), prod, generation, || {
                            control.is_shutdown()
                                || !control.is_playing()
                                || !generation.is_current(control.current_generation())
                        }) && generation.is_current(control.current_generation())
                        {
                            control.push_event(BackendEvent::Error { generation, error });
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::media::audio_ring::audio_ring_channel;

    #[test]
    fn backend_starts_idle_and_handles_commands_safely_before_open() {
        let mut backend = FfmpegMediaBackend::new(None);
        assert!(!backend.is_open());
        assert_eq!(backend.active_generation(), SeekGeneration::INITIAL);
        assert_eq!(backend.buffered_video_frames(), 0);
        assert!(backend.peek_video_frame_meta().is_none());
        assert!(backend.pop_video_frame().is_none());

        backend.play();
        backend.pause();
        backend.step_frame(true);
        backend.step_frame(false);
        backend.set_speed(PlaybackSpeed::new(1.5));
        backend.set_drift_ratio(1.001);
        backend.set_drift_ratio(f64::NAN);
        backend.select_audio_track(Some(TrackId(1)));
        backend.select_subtitle_track(Some(TrackId(2)));
        assert_eq!(backend.selected_subtitle_track(), Some(TrackId(2)));

        let gen2 = SeekGeneration::new(2);
        backend.seek(10_000_000, gen2);
        assert_eq!(backend.active_generation(), gen2);

        let (prod, _cons, _) = audio_ring_channel(DEFAULT_AUDIO_FORMAT, 40);
        backend.set_audio_producer(prod, DEFAULT_AUDIO_FORMAT);
        backend.clear_audio_producer();

        let mut events = Vec::new();
        backend.poll_events(&mut events);
        assert!(events.is_empty());
        backend.close();
        assert!(!backend.is_open());
    }

    #[test]
    fn opening_missing_local_file_emits_not_found_and_triggers_event_waker() {
        let woken = Arc::new(AtomicBool::new(false));
        let woken_cb = Arc::clone(&woken);
        let mut backend = FfmpegMediaBackend::new(None).with_event_waker(Arc::new(move || {
            woken_cb.store(true, Ordering::Release);
        }));

        let missing = std::env::temp_dir().join("mako_media_definitely_missing_fixture_12345.mkv");
        let gen1 = SeekGeneration::new(1);
        backend.open(&missing, gen1, &DecodeLimits::default());
        assert!(backend.is_open());
        assert_eq!(backend.active_generation(), gen1);

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut events = Vec::new();
        while Instant::now() < deadline {
            backend.poll_events(&mut events);
            if !events.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        assert!(woken.load(Ordering::Acquire), "event waker should fire");
        assert_eq!(events.len(), 1);
        match &events[0] {
            BackendEvent::Error {
                generation,
                error: MediaError::NotFound { path },
            } => {
                assert_eq!(*generation, gen1);
                assert!(path.contains("mako_media_definitely_missing_fixture_12345.mkv"));
            }
            other => panic!("expected MediaError::NotFound event, got {other:?}"),
        }

        backend.close();
        assert!(!backend.is_open());
    }

    #[test]
    fn session_control_emits_end_of_stream_once_after_both_streams_drain() {
        let gen1 = SeekGeneration::new(1);
        let gen2 = SeekGeneration::new(2);
        let control = SessionControl::new(gen1, PlaybackSpeed::NORMAL, 1.0, None, None, None);

        // Only video finished -> EOS must wait for audio too.
        control.mark_stream_eos(gen1, true);
        let mut events = Vec::new();
        control.drain_events(&mut events);
        assert!(events.is_empty());

        // Stale generation is ignored cleanly.
        control.mark_stream_eos(gen2, false);
        control.drain_events(&mut events);
        assert!(events.is_empty());

        // Audio finishes for gen1 -> emits EndOfStream exactly once.
        control.mark_stream_eos(gen1, false);
        control.mark_stream_eos(gen1, false);
        control.drain_events(&mut events);
        assert_eq!(events, vec![BackendEvent::EndOfStream { generation: gen1 }]);
    }
}
