//! Container demuxing, track/chapter discovery, and generation-tagged bounded packet queues.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::ffi::CStr;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use media_core::{
    AudioTrackInfo, Chapter, DecodeLimits, MediaError, MediaMetadata, SeekGeneration,
    SubtitleFormat, SubtitleTrackInfo, TrackId, TrackInventory, VideoTrackInfo,
};

use super::ffi::{
    AV_DISPOSITION_ATTACHED_PIC, AV_DISPOSITION_DEFAULT, AV_DISPOSITION_FORCED, AV_NOPTS_VALUE,
    AV_TIME_BASE, AVCodecParameters, AVMEDIA_TYPE_AUDIO, AVMEDIA_TYPE_SUBTITLE, AVMEDIA_TYPE_VIDEO,
    AVRational, FfmpegApi,
};
use super::wrappers::{
    AvPacket, FormatContext, StreamParams, map_color_descriptor, read_dict_any, read_dict_value,
    rescale_to_us,
};

/// Default bounded capacity for demuxed video packet queue (keeps memory bounded on 4K bitrates).
pub(crate) const VIDEO_PACKET_QUEUE_CAPACITY: usize = 64;
/// Default bounded capacity for demuxed audio packet queue.
pub(crate) const AUDIO_PACKET_QUEUE_CAPACITY: usize = 128;
/// Most chapters read from a file: each is a mark on the bar and a row in a menu.
const MAX_CHAPTERS: usize = 1_000;

/// Outcome of pushing an item into [`BoundedPacketQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueuePushStatus {
    Pushed,
    StaleGeneration,
    Closed,
}

/// Outcome of popping an item from [`BoundedPacketQueue`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QueuePopResult<T> {
    Item { item: T, generation: SeekGeneration },
    EndOfStream { generation: SeekGeneration },
    Closed,
}

struct QueueState<T> {
    items: VecDeque<(T, SeekGeneration)>,
    generation: SeekGeneration,
    eos: bool,
    closed: bool,
}

/// Thread-safe bounded queue with backpressure and instant generation-based seek invalidation.
pub(crate) struct BoundedPacketQueue<T> {
    capacity: usize,
    state: Mutex<QueueState<T>>,
    not_empty: Condvar,
    not_full: Condvar,
}

impl<T> BoundedPacketQueue<T> {
    pub(crate) fn new(capacity: usize, initial_generation: SeekGeneration) -> Self {
        Self {
            capacity: capacity.max(1),
            state: Mutex::new(QueueState {
                items: VecDeque::with_capacity(capacity.max(1)),
                generation: initial_generation,
                eos: false,
                closed: false,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
        }
    }

    /// Pushes `item` tagged with `generation`, blocking while full until space opens, a flush
    /// invalidates `generation`, or the queue closes.
    pub(crate) fn push(&self, item: T, generation: SeekGeneration) -> QueuePushStatus {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.closed {
                return QueuePushStatus::Closed;
            }
            if !generation.is_current(state.generation) {
                return QueuePushStatus::StaleGeneration;
            }
            if state.items.len() < self.capacity {
                state.items.push_back((item, generation));
                self.not_empty.notify_one();
                return QueuePushStatus::Pushed;
            }
            state = self
                .not_full
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Pops the next queued item, sleeping cleanly on a condvar (0% CPU) while empty.
    pub(crate) fn pop(&self) -> QueuePopResult<T> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.closed {
                return QueuePopResult::Closed;
            }
            if let Some((item, generation)) = state.items.pop_front() {
                self.not_full.notify_one();
                if generation.is_current(state.generation) {
                    return QueuePopResult::Item { item, generation };
                }
                continue;
            }
            if state.eos {
                return QueuePopResult::EndOfStream {
                    generation: state.generation,
                };
            }
            state = self
                .not_empty
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Waits up to `timeout` for the next item; returns `None` on timeout.
    pub(crate) fn pop_timeout(&self, timeout: Duration) -> Option<QueuePopResult<T>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.closed {
                return Some(QueuePopResult::Closed);
            }
            if let Some((item, generation)) = state.items.pop_front() {
                self.not_full.notify_one();
                if generation.is_current(state.generation) {
                    return Some(QueuePopResult::Item { item, generation });
                }
                continue;
            }
            if state.eos {
                return Some(QueuePopResult::EndOfStream {
                    generation: state.generation,
                });
            }
            let (next, wait_res) = self
                .not_empty
                .wait_timeout(state, timeout)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
            if wait_res.timed_out() {
                return None;
            }
        }
    }

    /// Marks clean end-of-stream for `generation` so consumers drain buffered decoder frames.
    pub(crate) fn mark_eos(&self, generation: SeekGeneration) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.closed && generation.is_current(state.generation) {
            state.eos = true;
            self.not_empty.notify_all();
        }
    }

    /// Advances the active generation, drops all stale queued packets, and wakes blocked threads.
    pub(crate) fn flush(&self, next_generation: SeekGeneration) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.generation = next_generation;
        state.items.clear();
        state.eos = false;
        self.not_full.notify_all();
        self.not_empty.notify_all();
    }

    /// Permanently closes the queue, clearing buffered packets and waking all waiters.
    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        state.items.clear();
        self.not_full.notify_all();
        self.not_empty.notify_all();
    }

    /// Pops the next queued item without blocking, skipping any stale-generation entries.
    pub(crate) fn try_pop(&self) -> Option<(T, SeekGeneration)> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some((item, generation)) = state.items.pop_front() {
            self.not_full.notify_one();
            if generation.is_current(state.generation) {
                return Some((item, generation));
            }
        }
        None
    }

    /// Inspects the front current-generation item without popping, discarding any leading stale
    /// items first.
    pub(crate) fn peek_with<R>(&self, f: impl FnOnce(&T, SeekGeneration) -> R) -> Option<R> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some((_, generation)) = state.items.front() {
            if generation.is_current(state.generation) {
                break;
            }
            state.items.pop_front();
            self.not_full.notify_one();
        }
        state
            .items
            .front()
            .map(|(item, generation)| f(item, *generation))
    }

    pub(crate) fn len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .items
            .len()
    }
}

/// High-level container demuxer wrapping [`FormatContext`] with track and chapter discovery.
pub(crate) struct Demuxer {
    format_ctx: FormatContext,
    metadata: MediaMetadata,
    tracks: TrackInventory,
    stream_time_bases: Vec<AVRational>,
}

impl Demuxer {
    /// Opens `path`, probes container streams/chapters, and validates safety [`DecodeLimits`].
    pub(crate) fn open(
        api: Arc<FfmpegApi>,
        path: &Path,
        limits: &DecodeLimits,
    ) -> Result<Self, MediaError> {
        let format_ctx = FormatContext::open(Arc::clone(&api), path, limits.allow_network)?;
        let (metadata, tracks, stream_time_bases) = probe_container(&api, &format_ctx, limits)?;
        Ok(Self {
            format_ctx,
            metadata,
            tracks,
            stream_time_bases,
        })
    }

    pub(crate) const fn metadata(&self) -> &MediaMetadata {
        &self.metadata
    }

    pub(crate) const fn tracks(&self) -> &TrackInventory {
        &self.tracks
    }

    pub(crate) fn stream_time_base(&self, stream_index: usize) -> Option<AVRational> {
        self.stream_time_bases.get(stream_index).copied()
    }

    /// A copy of the parameters of `stream_index`, that another thread may keep.
    pub(crate) fn stream_params(
        &self,
        api: &Arc<FfmpegApi>,
        stream_index: usize,
    ) -> Option<Arc<StreamParams>> {
        let source = self.codecpar_ptr(stream_index)?;
        // SAFETY: `source` belongs to `self`, which reads nothing during this call.
        unsafe { StreamParams::copy_of(api, source) }
    }

    /// Returns the raw `AVCodecParameters` pointer for `stream_index` (valid while `self` lives).
    fn codecpar_ptr(&self, stream_index: usize) -> Option<*const AVCodecParameters> {
        // SAFETY: `format_ctx` is live and `nb_streams` bounds `streams`.
        unsafe {
            let ctx = &*self.format_ctx.as_ptr();
            if stream_index >= ctx.nb_streams as usize || ctx.streams.is_null() {
                return None;
            }
            let stream = *ctx.streams.add(stream_index);
            if stream.is_null() || (*stream).codecpar.is_null() {
                return None;
            }
            Some((*stream).codecpar.cast_const())
        }
    }

    /// Copies the codec private `extradata` bytes for `stream_index` (e.g. MKV ASS subtitle header).
    pub(crate) fn extradata_bytes(&self, stream_index: usize) -> Vec<u8> {
        let Some(par) = self.codecpar_ptr(stream_index) else {
            return Vec::new();
        };
        // SAFETY: `par` points to a valid live `AVCodecParameters` owned by `self.format_ctx`.
        unsafe {
            let p = &*par;
            if p.extradata.is_null() || p.extradata_size <= 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(p.extradata, p.extradata_size as usize).to_vec()
            }
        }
    }

    /// Seeks to the nearest keyframe at or before `target_us` microseconds.
    pub(crate) fn seek_us(&mut self, target_us: i64) -> Result<(), MediaError> {
        self.format_ctx.seek_us(target_us)
    }

    /// Reads the next compressed packet from the container (`Ok(false)` on clean EOF).
    pub(crate) fn read_packet(&mut self, packet: &mut AvPacket) -> Result<bool, MediaError> {
        self.format_ctx.read_packet(packet)
    }
}

fn probe_container(
    api: &FfmpegApi,
    format_ctx: &FormatContext,
    limits: &DecodeLimits,
) -> Result<(MediaMetadata, TrackInventory, Vec<AVRational>), MediaError> {
    let mut video_tracks = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut subtitle_tracks = Vec::new();
    let mut time_bases = Vec::new();
    let mut artwork_available = false;

    // SAFETY: `format_ctx` is live and probed via `avformat_find_stream_info`.
    let (container_format, duration_us, bit_rate_bps, meta_dict, chapters) = unsafe {
        let ctx = &*format_ctx.as_ptr();
        let container_format = if !ctx.iformat.is_null() && !(*ctx.iformat).name.is_null() {
            Some(
                CStr::from_ptr((*ctx.iformat).name)
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            None
        };
        let duration_us = if ctx.duration != AV_NOPTS_VALUE && ctx.duration > 0 {
            Some(
                rescale_to_us(
                    ctx.duration,
                    AVRational {
                        num: 1,
                        den: AV_TIME_BASE as i32,
                    },
                )
                .unwrap_or(ctx.duration),
            )
        } else {
            None
        };
        let bit_rate_bps = (ctx.bit_rate > 0).then_some(ctx.bit_rate as u64);

        let nb_streams = ctx.nb_streams as usize;
        if !ctx.streams.is_null() {
            for idx in 0..nb_streams {
                let stream_ptr = *ctx.streams.add(idx);
                if stream_ptr.is_null() {
                    time_bases.push(AVRational { num: 1, den: 1 });
                    continue;
                }
                let stream = &*stream_ptr;
                time_bases.push(stream.time_base);
                if stream.codecpar.is_null() {
                    continue;
                }
                let par = &*stream.codecpar;
                let is_default = (stream.disposition & AV_DISPOSITION_DEFAULT) != 0;
                let is_forced = (stream.disposition & AV_DISPOSITION_FORCED) != 0;
                let is_attached_pic = (stream.disposition & AV_DISPOSITION_ATTACHED_PIC) != 0;
                let codec_name = codec_name_from_id(api, par.codec_id);
                let language = read_dict_value(api, stream.metadata, c"language");
                let title = read_dict_value(api, stream.metadata, c"title");

                match par.codec_type {
                    AVMEDIA_TYPE_VIDEO if is_attached_pic => {
                        artwork_available = true;
                    }
                    AVMEDIA_TYPE_VIDEO => {
                        let w = par.width.max(0) as u32;
                        let h = par.height.max(0) as u32;
                        if !limits.accepts_dimensions(w, h) {
                            return Err(MediaError::StreamLimitExceeded {
                                detail: format!(
                                    "video stream {idx} dimensions {w}x{h} exceed limit {}x{}",
                                    limits.max_width, limits.max_height
                                ),
                            });
                        }
                        let sar =
                            if par.sample_aspect_ratio.num > 0 && par.sample_aspect_ratio.den > 0 {
                                par.sample_aspect_ratio
                            } else if stream.sample_aspect_ratio.num > 0
                                && stream.sample_aspect_ratio.den > 0
                            {
                                stream.sample_aspect_ratio
                            } else {
                                AVRational { num: 1, den: 1 }
                            };
                        let fps = rational_to_fps(stream.avg_frame_rate)
                            .or_else(|| rational_to_fps(stream.r_frame_rate));
                        let bit_depth = if par.bits_per_raw_sample >= 10 { 10 } else { 8 };
                        let color = map_color_descriptor(
                            par.color_primaries,
                            par.color_trc,
                            par.color_space,
                            par.color_range,
                            bit_depth,
                        )
                        .resolved_for_dimensions(w, h);
                        video_tracks.push(VideoTrackInfo {
                            id: TrackId(idx as u32),
                            codec: codec_name,
                            width: w,
                            height: h,
                            sar_num: sar.num as u32,
                            sar_den: sar.den as u32,
                            frame_rate_fps: fps,
                            color,
                            title,
                            is_default,
                        });
                    }
                    AVMEDIA_TYPE_AUDIO => {
                        let channels = par.ch_layout.nb_channels.max(1) as u16;
                        let sample_rate = par.sample_rate.max(1) as u32;
                        audio_tracks.push(AudioTrackInfo {
                            id: TrackId(idx as u32),
                            codec: codec_name,
                            channels,
                            sample_rate,
                            language,
                            title,
                            is_default,
                        });
                    }
                    AVMEDIA_TYPE_SUBTITLE => {
                        let format = subtitle_format_from_codec(&codec_name);
                        subtitle_tracks.push(SubtitleTrackInfo {
                            id: TrackId(idx as u32),
                            format,
                            language,
                            title,
                            is_default,
                            is_forced,
                            external_path: None,
                        });
                    }
                    _ => {}
                }
            }
        }

        let mut chapters = Vec::new();
        if !ctx.chapters.is_null() {
            for idx in 0..(ctx.nb_chapters as usize).min(MAX_CHAPTERS) {
                let ch_ptr = *ctx.chapters.add(idx);
                if ch_ptr.is_null() {
                    continue;
                }
                let ch = &*ch_ptr;
                let start_us = rescale_to_us(ch.start, ch.time_base).unwrap_or(0).max(0);
                let end_us = rescale_to_us(ch.end, ch.time_base)
                    .unwrap_or(start_us)
                    .max(start_us);
                let title = read_dict_value(api, ch.metadata, c"title").unwrap_or_default();
                chapters.push(Chapter {
                    index: idx,
                    title,
                    start_us,
                    end_us,
                });
            }
        }
        (
            container_format,
            duration_us,
            bit_rate_bps,
            ctx.metadata,
            chapters,
        )
    };

    let title = read_dict_any(api, meta_dict, &[c"title", c"TITLE"]);
    let artist = read_dict_any(api, meta_dict, &[c"artist", c"ARTIST"]);
    let album = read_dict_any(api, meta_dict, &[c"album", c"ALBUM"]);
    let album_artist = read_dict_any(api, meta_dict, &[c"album_artist", c"ALBUM_ARTIST"]);
    let track_number = read_dict_any(api, meta_dict, &[c"track", c"TRACK"]).and_then(|s| {
        s.split('/')
            .next()
            .and_then(|n| n.trim().parse::<u32>().ok())
    });
    let year = read_dict_any(api, meta_dict, &[c"date", c"DATE", c"year", c"YEAR"])
        .and_then(|s| s.get(..4).and_then(|y| y.parse::<u32>().ok()));

    let metadata = MediaMetadata {
        title,
        artist,
        album,
        album_artist,
        track_number,
        year,
        container_format,
        duration_us,
        bit_rate_bps,
        has_video: !video_tracks.is_empty(),
        has_audio: !audio_tracks.is_empty(),
        artwork_available,
        chapters,
    };
    let tracks = TrackInventory::new(video_tracks, audio_tracks, subtitle_tracks);
    Ok((metadata, tracks, time_bases))
}

fn codec_name_from_id(api: &FfmpegApi, codec_id: i32) -> String {
    // SAFETY: `avcodec_get_name` always returns a valid static NUL-terminated string.
    let ptr = unsafe { (api.avcodec_get_name)(codec_id) };
    if ptr.is_null() {
        return format!("codec_{codec_id}");
    }
    // SAFETY: Static string owned by libavcodec.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn rational_to_fps(r: AVRational) -> Option<f32> {
    if r.num > 0 && r.den > 0 {
        let fps = r.num as f64 / r.den as f64;
        if fps.is_finite() && fps > 0.0 && fps <= 1_000.0 {
            return Some(fps as f32);
        }
    }
    None
}

pub(crate) fn subtitle_format_from_codec(codec_name: &str) -> SubtitleFormat {
    match codec_name.to_ascii_lowercase().as_str() {
        "subrip" | "srt" => SubtitleFormat::Srt,
        "webvtt" => SubtitleFormat::WebVtt,
        "ass" | "ssa" => SubtitleFormat::Ass,
        "hdmv_pgs_subtitle" | "pgssub" => SubtitleFormat::Pgs,
        "dvd_subtitle" | "vobsub" => SubtitleFormat::VobSub,
        "dvb_subtitle" => SubtitleFormat::Dvb,
        _ => SubtitleFormat::Unknown,
    }
}

/// Estimates uncompressed DPB memory footprint (in bytes) for a video stream to guard against
/// hostile or malformed containers with excessive reference frames or dimensions.
pub(crate) fn estimate_dpb_bytes(
    width: u32,
    height: u32,
    bit_depth: u8,
    reference_frames: u32,
) -> usize {
    let bytes_per_sample = if bit_depth > 8 { 2usize } else { 1usize };
    // 4:2:0 uses 1.5 samples per pixel; multiply by 3/2 conservatively.
    let pixels = (width as usize).saturating_mul(height as usize);
    let frame_bytes = pixels
        .saturating_mul(3)
        .saturating_div(2)
        .saturating_mul(bytes_per_sample);
    let refs = reference_frames.clamp(1, 32) as usize;
    frame_bytes.saturating_mul(refs)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn bounded_packet_queue_enforces_backpressure_and_generation_flush() {
        let gen1 = SeekGeneration::new(1);
        let gen2 = SeekGeneration::new(2);
        let queue = Arc::new(BoundedPacketQueue::<u32>::new(2, gen1));

        assert_eq!(queue.push(10, gen1), QueuePushStatus::Pushed);
        assert_eq!(queue.push(20, gen1), QueuePushStatus::Pushed);
        assert_eq!(queue.len(), 2);

        // Stale generation push is rejected immediately without blocking.
        assert_eq!(
            queue.push(99, SeekGeneration::INITIAL),
            QueuePushStatus::StaleGeneration
        );

        // Peek inspects front without popping.
        assert_eq!(queue.peek_with(|&v, g| (v, g)), Some((10, gen1)));
        assert_eq!(queue.len(), 2);

        // Third push blocks on full capacity until `flush(gen2)` invalidates gen1.
        let producer_q = Arc::clone(&queue);
        let producer = thread::spawn(move || producer_q.push(30, gen1));
        thread::sleep(Duration::from_millis(20));
        queue.flush(gen2);
        assert_eq!(producer.join().unwrap(), QueuePushStatus::StaleGeneration);
        assert_eq!(queue.len(), 0);
        assert_eq!(queue.try_pop(), None);

        // Fresh gen2 items flow normally and drain before EOS.
        assert_eq!(queue.push(40, gen2), QueuePushStatus::Pushed);
        queue.mark_eos(gen2);
        assert_eq!(queue.try_pop(), Some((40, gen2)));
        assert_eq!(
            queue.pop(),
            QueuePopResult::EndOfStream { generation: gen2 }
        );

        // Close wakes blocked consumers cleanly.
        queue.flush(SeekGeneration::new(3));
        let consumer_q = Arc::clone(&queue);
        let consumer = thread::spawn(move || consumer_q.pop());
        thread::sleep(Duration::from_millis(20));
        queue.close();
        assert_eq!(consumer.join().unwrap(), QueuePopResult::Closed);
        assert_eq!(
            queue.push(50, SeekGeneration::new(3)),
            QueuePushStatus::Closed
        );
    }

    #[test]
    fn subtitle_format_mapping_and_dpb_estimation_cover_expected_bounds() {
        assert_eq!(subtitle_format_from_codec("subrip"), SubtitleFormat::Srt);
        assert_eq!(subtitle_format_from_codec("WebVTT"), SubtitleFormat::WebVtt);
        assert_eq!(subtitle_format_from_codec("ASS"), SubtitleFormat::Ass);
        assert_eq!(
            subtitle_format_from_codec("hdmv_pgs_subtitle"),
            SubtitleFormat::Pgs
        );
        assert_eq!(
            subtitle_format_from_codec("dvd_subtitle"),
            SubtitleFormat::VobSub
        );
        assert_eq!(
            subtitle_format_from_codec("dvb_subtitle"),
            SubtitleFormat::Dvb
        );
        assert_eq!(
            subtitle_format_from_codec("mov_text"),
            SubtitleFormat::Unknown
        );

        // 1920x1080 8-bit 4:2:0 * 16 refs = 49,766,400 bytes (~47.5 MiB).
        assert_eq!(estimate_dpb_bytes(1920, 1080, 8, 16), 49_766_400);
        // 3840x2160 10-bit 4:2:0 * 16 refs = 398,131,200 bytes (~379.7 MiB < 512 MiB).
        assert_eq!(estimate_dpb_bytes(3840, 2160, 10, 16), 398_131_200);
        // Reference frame clamping (0 -> 1, 999 -> 32).
        assert_eq!(
            estimate_dpb_bytes(640, 360, 8, 0),
            estimate_dpb_bytes(640, 360, 8, 1)
        );
        assert_eq!(
            estimate_dpb_bytes(640, 360, 8, 999),
            estimate_dpb_bytes(640, 360, 8, 32)
        );
    }
}
