//! Low-priority background keyframe thumbnail worker and pure-Rust YUV→BGRA thumbnail scaler.
//!
//! # Design & Idle Guarantees
//! - **0 threads before `open()` and after `close()`**.
//! - **Lazy file open**: the worker sleeps on a `Condvar` at 0% CPU until the user actually hovers
//!   over the timeline bar; watching a video without scrubbing allocates zero FFmpeg handles.
//! - **Software-only isolated decode**: forces `allow_hardware_decode = false` so scrub previews
//!   never contend with the main playback `D3D11VA` decoder or audio thread.
//! - **Latest-wins coalescing & 16 MiB bounded LRU cache**: rapid pointer sweeps cancel obsolete
//!   buckets and never exceed [`media_core::DEFAULT_THUMBNAIL_CACHE_BYTES`].

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use media_core::{
    ColorDescriptor, ColorRange, ColorSpace, ColorTransfer, DecodeLimits, PixelFormat, ScrubBucket,
    ScrubThumbnailRequest, SeekGeneration, THUMBNAIL_MAX_HEIGHT, THUMBNAIL_MAX_WIDTH,
    ThumbnailCache, ThumbnailImage, fit_thumbnail_dimensions,
};

use super::backend::ffmpeg::demuxer::Demuxer;
use super::backend::ffmpeg::ffi::{AVRational, FfmpegApi};
use super::backend::ffmpeg::session::WakeCallback;
use super::backend::ffmpeg::video_decoder::{DecodedVideoFrame, VideoDecoder, VideoStreamConfig};
use super::backend::ffmpeg::wrappers::AvPacket;
use super::backend::mf::MfThumbnailReader;
use super::video_pipeline::VideoFrameSurface;

/// Cap on compressed packets scanned per scrub keyframe seek so broken files never stall.
const MAX_PACKETS_PER_THUMBNAIL: usize = 96;

struct WorkerShared {
    shutdown: AtomicBool,
    pending_request: Mutex<Option<ScrubThumbnailRequest>>,
    wake_cv: Condvar,
    cache: Mutex<ThumbnailCache>,
    waker: Option<WakeCallback>,
}

/// Asynchronous scrub-preview thumbnail decoder backed by a bounded LRU [`ThumbnailCache`].
pub struct ThumbnailWorker {
    shared: Arc<WorkerShared>,
    thread: Option<JoinHandle<()>>,
    max_width: u32,
    max_height: u32,
}

impl Default for ThumbnailWorker {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ThumbnailWorker {
    /// Creates an idle thumbnail worker with zero threads and an empty 16 MiB LRU cache.
    pub fn new(waker: Option<WakeCallback>) -> Self {
        Self {
            shared: Arc::new(WorkerShared {
                shutdown: AtomicBool::new(false),
                pending_request: Mutex::new(None),
                wake_cv: Condvar::new(),
                cache: Mutex::new(ThumbnailCache::default()),
                waker,
            }),
            thread: None,
            max_width: THUMBNAIL_MAX_WIDTH,
            max_height: THUMBNAIL_MAX_HEIGHT,
        }
    }

    /// Starts the lazy background thumbnail worker for `source`.
    ///
    /// The worker stays asleep on a `Condvar` (0% CPU, file not yet opened) until [`Self::request`]
    /// is invoked by a timeline hover.
    pub fn open(&mut self, source: &Path, limits: DecodeLimits) {
        self.close();
        self.shared.shutdown.store(false, Ordering::Release);
        {
            let mut cache = self
                .shared
                .cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache.clear();
        }
        {
            let mut pending = self
                .shared
                .pending_request
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *pending = None;
        }

        let path = source.to_path_buf();
        let sw_limits = DecodeLimits {
            allow_hardware_decode: false,
            ..limits
        };
        let shared = Arc::clone(&self.shared);
        let max_w = self.max_width;
        let max_h = self.max_height;

        if let Ok(handle) = thread::Builder::new()
            .name("mako-media-thumb".into())
            .spawn(move || worker_main(path, sw_limits, max_w, max_h, shared))
        {
            self.thread = Some(handle);
        }
    }

    /// Stops and joins the background worker and frees all cached thumbnails (0 bytes idle).
    pub fn close(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        {
            let mut pending = self
                .shared
                .pending_request
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *pending = None;
        }
        self.shared.wake_cv.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.shared
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Submits a latest-wins thumbnail decode request; skips waking the worker if already cached.
    pub fn request(&self, req: ScrubThumbnailRequest) {
        if self.thread.is_none() {
            return;
        }
        {
            let cache = self
                .shared
                .cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cache.contains(req.bucket) {
                return;
            }
        }
        {
            let mut pending = self
                .shared
                .pending_request
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *pending = Some(req);
        }
        self.shared.wake_cv.notify_one();
    }

    /// Cancels any pending unstarted thumbnail decode request (e.g. when pointer leaves timeline).
    pub fn cancel_pending(&self) {
        let mut pending = self
            .shared
            .pending_request
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *pending = None;
    }

    /// Reads an exact cached thumbnail for `bucket`, promoting it in LRU order.
    pub fn get_exact(&self, bucket: ScrubBucket) -> Option<ThumbnailImage> {
        self.shared
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_exact(bucket)
            .cloned()
    }

    /// Reads the nearest cached thumbnail within `max_distance_us` as an immediate fallback.
    pub fn get_nearest(&self, pts_us: i64, max_distance_us: i64) -> Option<ThumbnailImage> {
        self.shared
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_nearest(pts_us, max_distance_us)
            .cloned()
    }

    /// Runs a read-only inspection against the shared [`ThumbnailCache`].
    pub fn with_cache<R>(&self, f: impl FnOnce(&ThumbnailCache) -> R) -> R {
        let cache = self
            .shared
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        f(&cache)
    }

    pub const fn is_open(&self) -> bool {
        self.thread.is_some()
    }
}

impl Drop for ThumbnailWorker {
    fn drop(&mut self) {
        self.close();
    }
}

struct LazyThumbDecoder {
    api: Arc<FfmpegApi>,
    demuxer: Demuxer,
    video_stream_index: usize,
    decoder: VideoDecoder,
    packet: AvPacket,
}

impl LazyThumbDecoder {
    fn open(path: &Path, limits: &DecodeLimits) -> Option<Self> {
        if !limits.allow_network && !path.exists() {
            return None;
        }
        let api = FfmpegApi::load().ok()?;
        let demuxer = Demuxer::open(Arc::clone(&api), path, limits).ok()?;
        let v_track = demuxer
            .tracks()
            .video
            .iter()
            .find(|t| t.is_default)
            .or_else(|| demuxer.tracks().video.first())?;
        let v_idx = v_track.id.0 as usize;
        let params = demuxer.stream_params(&api, v_idx)?;
        let time_base = demuxer.stream_time_base(v_idx).unwrap_or(AVRational {
            num: 1,
            den: 90_000,
        });
        let cfg = VideoStreamConfig {
            params,
            time_base,
            width: v_track.width,
            height: v_track.height,
            color: v_track.color,
            limits: *limits,
        };
        let decoder = VideoDecoder::open(Arc::clone(&api), cfg, None).ok()?;
        let packet = AvPacket::new(Arc::clone(&api)).ok()?;
        Some(Self {
            api,
            demuxer,
            video_stream_index: v_idx,
            decoder,
            packet,
        })
    }

    fn decode_keyframe_at(
        &mut self,
        target_pts_us: i64,
        generation: SeekGeneration,
        max_w: u32,
        max_h: u32,
        should_cancel: impl Fn() -> bool,
    ) -> Option<ThumbnailImage> {
        self.demuxer.seek_us(target_pts_us.max(0)).ok()?;
        self.decoder.flush();
        let _ = &self.api;

        let mut decoded: Vec<DecodedVideoFrame> = Vec::with_capacity(2);
        for _ in 0..MAX_PACKETS_PER_THUMBNAIL {
            if should_cancel() {
                return None;
            }
            match self.demuxer.read_packet(&mut self.packet) {
                Ok(false) => break,
                Ok(true) => {
                    if self.packet.stream_index() != self.video_stream_index as i32 {
                        continue;
                    }
                    decoded.clear();
                    if self
                        .decoder
                        .decode_packet(Some(&self.packet), generation, &mut decoded)
                        .is_err()
                    {
                        return None;
                    }
                    if let Some(frame) = decoded.drain(..).next() {
                        let surface = frame.as_surface()?;
                        return downscale_surface_to_thumbnail(
                            &surface,
                            frame.meta.color,
                            frame.meta.pts_us,
                            max_w,
                            max_h,
                        );
                    }
                }
                Err(_) => return None,
            }
        }

        // Drain decoder on short clips near EOF.
        decoded.clear();
        let _ = self.decoder.decode_packet(None, generation, &mut decoded);
        let frame = decoded.into_iter().next()?;
        let surface = frame.as_surface()?;
        downscale_surface_to_thumbnail(&surface, frame.meta.color, frame.meta.pts_us, max_w, max_h)
    }
}

enum ThumbDecoder {
    Ffmpeg(Box<LazyThumbDecoder>),
    Mf(MfThumbnailReader),
}

fn worker_main(
    path: PathBuf,
    limits: DecodeLimits,
    max_w: u32,
    max_h: u32,
    shared: Arc<WorkerShared>,
) {
    let mut decoder: Option<ThumbDecoder> = None;
    let mut open_failed = false;

    loop {
        let req = {
            let mut pending = shared
                .pending_request
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            while pending.is_none() && !shared.shutdown.load(Ordering::Acquire) {
                pending = shared
                    .wake_cv
                    .wait(pending)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if shared.shutdown.load(Ordering::Acquire) {
                break;
            }
            pending.take()
        };

        let Some(req) = req else {
            continue;
        };

        if open_failed {
            continue;
        }
        if decoder.is_none() {
            if let Some(ffmpeg) = LazyThumbDecoder::open(&path, &limits) {
                decoder = Some(ThumbDecoder::Ffmpeg(Box::new(ffmpeg)));
            } else if FfmpegApi::load().is_err()
                && let Some(mf) = MfThumbnailReader::open(&path)
            {
                decoder = Some(ThumbDecoder::Mf(mf));
            } else {
                // Permanently stop retrying for audio-only or unreadable files.
                open_failed = true;
                continue;
            }
        }

        let should_cancel = || {
            shared.shutdown.load(Ordering::Acquire)
                || shared
                    .pending_request
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some()
        };
        let thumb = match decoder.as_mut() {
            Some(ThumbDecoder::Ffmpeg(dec)) => dec.decode_keyframe_at(
                req.target_pts_us,
                req.generation,
                max_w,
                max_h,
                should_cancel,
            ),
            Some(ThumbDecoder::Mf(mf)) => {
                mf.decode_at(req.target_pts_us, max_w, max_h, should_cancel)
            }
            None => None,
        };

        if let Some(image) = thumb {
            {
                let mut cache = shared.cache.lock().unwrap_or_else(PoisonError::into_inner);
                cache.insert(req.bucket, image);
            }
            if let Some(waker) = &shared.waker {
                waker();
            }
        }
    }

    // Explicit drop order: release FFmpeg/MF handles cleanly before the worker thread exits.
    drop(decoder);
}

/// Converts and downscales a software [`VideoFrameSurface`] into a premultiplied BGRA8
/// [`ThumbnailImage`] fitting inside `(max_w, max_h)` without requiring `libswscale`.
pub(crate) fn downscale_surface_to_thumbnail(
    surface: &VideoFrameSurface<'_>,
    color: ColorDescriptor,
    pts_us: i64,
    max_w: u32,
    max_h: u32,
) -> Option<ThumbnailImage> {
    let VideoFrameSurface::SoftwarePlanes {
        plane0,
        stride0,
        plane1,
        stride1,
        plane2,
        stride2,
        width,
        height,
        format,
    } = *surface
    else {
        return None;
    };

    let (out_w, out_h) = fit_thumbnail_dimensions(width, height, max_w, max_h);
    if out_w == 0 || out_h == 0 {
        return None;
    }

    let resolved = color.resolved_for_dimensions(width, height);
    let is_full = resolved.range == ColorRange::Full;
    let is_hdr = matches!(
        resolved.transfer,
        ColorTransfer::Smpte2084Pq | ColorTransfer::AribStdB67Hlg
    );
    let (kr, kb) = match resolved.space {
        ColorSpace::Bt601 => (0.299_f32, 0.114_f32),
        ColorSpace::Bt2020Ncl => (0.2627_f32, 0.0593_f32),
        _ => (0.2126_f32, 0.0722_f32), // BT.709 default
    };
    let kg = 1.0 - kr - kb;

    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let sw = width as usize;
    let sh = height as usize;
    let s0 = stride0 as usize;
    let s1 = stride1 as usize;
    let s2 = stride2 as usize;

    for dy in 0..(out_h as usize) {
        let sy = ((dy as f32 + 0.5) * (sh as f32 / out_h as f32))
            .floor()
            .clamp(0.0, (sh - 1) as f32) as usize;
        let dst_row = dy * (out_w as usize) * 4;

        for dx in 0..(out_w as usize) {
            let sx = ((dx as f32 + 0.5) * (sw as f32 / out_w as f32))
                .floor()
                .clamp(0.0, (sw - 1) as f32) as usize;

            let (r_u8, g_u8, b_u8) = match format {
                PixelFormat::Bgra8 => {
                    let i = sy * s0 + sx * 4;
                    if i + 3 >= plane0.len() {
                        (0, 0, 0)
                    } else {
                        (plane0[i + 2], plane0[i + 1], plane0[i])
                    }
                }
                _ => {
                    let (y_norm, cb_norm, cr_norm) =
                        sample_yuv_normalized(format, plane0, s0, plane1, s1, plane2, s2, sx, sy);
                    yuv_to_rgb8(y_norm, cb_norm, cr_norm, is_full, kr, kg, kb, is_hdr)
                }
            };

            let di = dst_row + dx * 4;
            out[di] = b_u8;
            out[di + 1] = g_u8;
            out[di + 2] = r_u8;
            out[di + 3] = 255;
        }
    }

    ThumbnailImage::new(out_w, out_h, pts_us, out)
}

#[allow(clippy::too_many_arguments)]
fn sample_yuv_normalized(
    format: PixelFormat,
    p0: &[u8],
    s0: usize,
    p1: Option<&[u8]>,
    s1: usize,
    p2: Option<&[u8]>,
    s2: usize,
    sx: usize,
    sy: usize,
) -> (f32, f32, f32) {
    match format {
        PixelFormat::Nv12 => {
            let y = f32::from(*p0.get(sy * s0 + sx).unwrap_or(&16)) / 255.0;
            let uv_idx = (sy / 2) * s1 + (sx & !1);
            let cb = p1
                .and_then(|b| b.get(uv_idx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            let cr = p1
                .and_then(|b| b.get(uv_idx + 1))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            (y, cb, cr)
        }
        PixelFormat::P010 => {
            let y = read_u16_le(p0, sy * s0 + sx * 2).unwrap_or(4_096) as f32 / 65_535.0;
            let uv_idx = (sy / 2) * s1 + (sx & !1) * 2;
            let cb = p1
                .and_then(|b| read_u16_le(b, uv_idx))
                .map_or(0.5, |v| v as f32 / 65_535.0);
            let cr = p1
                .and_then(|b| read_u16_le(b, uv_idx + 2))
                .map_or(0.5, |v| v as f32 / 65_535.0);
            (y, cb, cr)
        }
        PixelFormat::Yuv420p => {
            let y = f32::from(*p0.get(sy * s0 + sx).unwrap_or(&16)) / 255.0;
            let cx = sx / 2;
            let cy = sy / 2;
            let cb = p1
                .and_then(|b| b.get(cy * s1 + cx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            let cr = p2
                .and_then(|b| b.get(cy * s2 + cx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            (y, cb, cr)
        }
        PixelFormat::Yuv420p10 => {
            let y = (read_u16_le(p0, sy * s0 + sx * 2).unwrap_or(64) & 0x03FF) as f32 / 1_023.0;
            let cx = sx / 2;
            let cy = sy / 2;
            let cb = p1
                .and_then(|b| read_u16_le(b, cy * s1 + cx * 2))
                .map_or(0.5, |v| (v & 0x03FF) as f32 / 1_023.0);
            let cr = p2
                .and_then(|b| read_u16_le(b, cy * s2 + cx * 2))
                .map_or(0.5, |v| (v & 0x03FF) as f32 / 1_023.0);
            (y, cb, cr)
        }
        PixelFormat::Yuv422p => {
            let y = f32::from(*p0.get(sy * s0 + sx).unwrap_or(&16)) / 255.0;
            let cx = sx / 2;
            let cb = p1
                .and_then(|b| b.get(sy * s1 + cx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            let cr = p2
                .and_then(|b| b.get(sy * s2 + cx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            (y, cb, cr)
        }
        PixelFormat::Yuv444p => {
            let y = f32::from(*p0.get(sy * s0 + sx).unwrap_or(&16)) / 255.0;
            let cb = p1
                .and_then(|b| b.get(sy * s1 + sx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            let cr = p2
                .and_then(|b| b.get(sy * s2 + sx))
                .map_or(0.5, |&v| f32::from(v) / 255.0);
            (y, cb, cr)
        }
        PixelFormat::Bgra8 => (0.0, 0.5, 0.5),
    }
}

#[inline]
fn read_u16_le(buf: &[u8], offset: usize) -> Option<u16> {
    let lo = *buf.get(offset)?;
    let hi = *buf.get(offset + 1)?;
    Some(u16::from_le_bytes([lo, hi]))
}

#[allow(clippy::too_many_arguments)]
fn yuv_to_rgb8(
    y_norm: f32,
    cb_norm: f32,
    cr_norm: f32,
    is_full: bool,
    kr: f32,
    kg: f32,
    kb: f32,
    is_hdr: bool,
) -> (u8, u8, u8) {
    let (y, cb, cr) = if is_full {
        (y_norm, cb_norm - 0.5, cr_norm - 0.5)
    } else {
        (
            ((y_norm - (16.0 / 255.0)) * (255.0 / 219.0)).clamp(0.0, 1.0),
            (cb_norm - (128.0 / 255.0)) * (255.0 / 224.0),
            (cr_norm - (128.0 / 255.0)) * (255.0 / 224.0),
        )
    };

    let mut r = (y + 2.0 * (1.0 - kr) * cr).clamp(0.0, 1.0);
    let mut g =
        (y - (2.0 * kb * (1.0 - kb) / kg) * cb - (2.0 * kr * (1.0 - kr) / kg) * cr).clamp(0.0, 1.0);
    let mut b = (y + 2.0 * (1.0 - kb) * cb).clamp(0.0, 1.0);

    if is_hdr {
        // Gentle SDR curve so PQ/HLG scrub thumbnails look vivid without clipping highlights.
        r = (r * 1.45 / (1.0 + r * 0.45)).clamp(0.0, 1.0);
        g = (g * 1.45 / (1.0 + g * 0.45)).clamp(0.0, 1.0);
        b = (b * 1.45 / (1.0 + b * 0.45)).clamp(0.0, 1.0);
    }

    (
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_yuv420p_and_nv12_produce_accurate_bgra_thumbnails() {
        // 16x16 pure limited-range white YUV420P (Y=235, U=128, V=128).
        let y_plane = vec![235u8; 16 * 16];
        let u_plane = vec![128u8; 8 * 8];
        let v_plane = vec![128u8; 8 * 8];
        let surface = VideoFrameSurface::SoftwarePlanes {
            plane0: &y_plane,
            stride0: 16,
            plane1: Some(&u_plane),
            stride1: 8,
            plane2: Some(&v_plane),
            stride2: 8,
            width: 16,
            height: 16,
            format: PixelFormat::Yuv420p,
        };
        let thumb = downscale_surface_to_thumbnail(
            &surface,
            ColorDescriptor::sdr_bt709(),
            12_000_000,
            8,
            8,
        )
        .expect("thumbnail");
        assert_eq!((thumb.width, thumb.height), (8, 8));
        assert_eq!(thumb.pts_us, 12_000_000);
        // Every pixel should be opaque white (~255, 255, 255, 255).
        for px in thumb.pixels_bgra.as_chunks::<4>().0 {
            assert!(px[0] >= 253 && px[1] >= 253 && px[2] >= 253 && px[3] == 255);
        }

        // 16x16 limited-range black NV12 (Y=16, UV=128).
        let y_blk = vec![16u8; 16 * 16];
        let uv_blk = vec![128u8; 16 * 8];
        let nv12 = VideoFrameSurface::SoftwarePlanes {
            plane0: &y_blk,
            stride0: 16,
            plane1: Some(&uv_blk),
            stride1: 16,
            plane2: None,
            stride2: 0,
            width: 16,
            height: 16,
            format: PixelFormat::Nv12,
        };
        let dark =
            downscale_surface_to_thumbnail(&nv12, ColorDescriptor::sdr_bt709(), 0, 8, 8).unwrap();
        for px in dark.pixels_bgra.as_chunks::<4>().0 {
            assert!(px[0] <= 2 && px[1] <= 2 && px[2] <= 2 && px[3] == 255);
        }
    }

    #[test]
    fn thumbnail_worker_starts_idle_and_shuts_down_cleanly_on_missing_file() {
        let mut worker = ThumbnailWorker::new(None);
        assert!(!worker.is_open());

        let missing = std::env::temp_dir().join("mako_thumb_missing_fixture_999.mkv");
        worker.open(&missing, DecodeLimits::default());
        assert!(worker.is_open());

        let bucket = ScrubBucket::from_pts(10_000_000, 120_000_000);
        worker.request(ScrubThumbnailRequest {
            bucket,
            target_pts_us: 10_000_000,
            generation: SeekGeneration::new(1),
        });
        worker.cancel_pending();
        assert!(worker.get_exact(bucket).is_none());
        assert!(worker.get_nearest(10_000_000, 5_000_000).is_none());

        worker.close();
        assert!(!worker.is_open());
        assert_eq!(worker.with_cache(ThumbnailCache::len), 0);
    }

    #[test]
    fn thumbnail_worker_stops_retrying_audio_only_files_cleanly() {
        let dir = std::env::temp_dir().join(format!("mako-thumb-audio-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("silent.wav");
        let data_bytes = 9_600u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&48_000u32.to_le_bytes());
        wav.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        wav.resize(44 + data_bytes as usize, 0);
        std::fs::write(&wav_path, &wav).expect("write temp audio wav");

        let mut worker = ThumbnailWorker::new(None);
        worker.open(&wav_path, DecodeLimits::default());
        for pts in [1_000_000, 5_000_000] {
            worker.request(ScrubThumbnailRequest {
                bucket: ScrubBucket::from_pts(pts, 60_000_000),
                target_pts_us: pts,
                generation: SeekGeneration::new(1),
            });
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(worker.with_cache(ThumbnailCache::len), 0);
        worker.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
