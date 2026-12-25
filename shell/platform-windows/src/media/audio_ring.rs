//! Lock-free SPSC audio ring buffer and [`media_core::MasterClock`] synchronization bridge.
//!
//! The consumer side ([`AudioRingConsumer`]) is strictly real-time safe: zero heap allocations,
//! zero mutexes, and zero blocking I/O inside the audio render callback.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use media_core::{AudioFormat, MasterClock, PlaybackSpeed, SeekGeneration, Volume};
use rtrb::{Consumer, Producer, RingBuffer};

/// Default ring buffer capacity in milliseconds (120 ms = 4x WASAPI 30 ms buffer, giving solid
/// jitter immunity while keeping speed transitions responsive).
pub const DEFAULT_RING_CAPACITY_MS: u32 = 120;

/// Sentinel stored in `written_pts_us` before the first audio sample arrives or after a flush.
const NO_WRITTEN_PTS: i64 = -1;

/// Capacity of the companion lock-free chunk-metadata ring (far above max chunks in 120 ms).
const STAMP_RING_CAPACITY: usize = 1024;

/// Per-chunk timing metadata traveling alongside PCM samples in a lock-free SPSC ring so
/// mid-stream playback speed changes never distort the media duration of already-queued audio.
#[derive(Clone, Copy, Debug)]
struct AudioChunkStamp {
    frames: u32,
    media_us: i64,
    speed: f32,
    flush_gen: u64,
}

/// Lock-free telemetry and control state shared across decoder, real-time audio thread, and clock.
pub struct AudioClockShared {
    written_pts_us: AtomicI64,
    queued_frames: AtomicUsize,
    queued_media_us: AtomicI64,
    device_latency_us: AtomicI64,
    underrun_count: AtomicU64,
    flush_generation: AtomicU64,
    seek_generation: AtomicU64,
    sample_rate: AtomicU32,
    channels: AtomicU16,
    gain_bits: AtomicU32,
    speed_bits: AtomicU32,
    active_speed_bits: AtomicU32,
}

impl AudioClockShared {
    fn new(format: AudioFormat) -> Self {
        let normal_bits = PlaybackSpeed::NORMAL.as_f32().to_bits();
        Self {
            written_pts_us: AtomicI64::new(NO_WRITTEN_PTS),
            queued_frames: AtomicUsize::new(0),
            queued_media_us: AtomicI64::new(0),
            device_latency_us: AtomicI64::new(0),
            underrun_count: AtomicU64::new(0),
            flush_generation: AtomicU64::new(0),
            seek_generation: AtomicU64::new(0),
            sample_rate: AtomicU32::new(format.sample_rate.max(1)),
            channels: AtomicU16::new(format.channels.max(1)),
            gain_bits: AtomicU32::new(Volume::FULL.as_f32().to_bits()),
            speed_bits: AtomicU32::new(normal_bits),
            active_speed_bits: AtomicU32::new(normal_bits),
        }
    }

    /// Negotiated audio format of the ring buffer.
    pub fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: self.sample_rate.load(Ordering::Acquire),
            channels: self.channels.load(Ordering::Acquire),
        }
    }

    /// Updates effective linear audio gain atomically (0.0 when muted).
    pub fn set_gain(&self, volume: Volume, muted: bool) {
        let gain = if muted { 0.0 } else { volume.as_f32() };
        self.gain_bits.store(gain.to_bits(), Ordering::Release);
    }

    /// Reads the current effective linear gain without locking.
    #[inline]
    pub fn effective_gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Acquire))
    }

    /// Updates playback speed for newly produced audio chunks without distorting the media
    /// duration of samples already queued in the ring buffer.
    pub fn set_speed(&self, speed: PlaybackSpeed) {
        let bits = speed.as_f32().to_bits();
        self.speed_bits.store(bits, Ordering::Release);
        if self.queued_frames.load(Ordering::Acquire) == 0 {
            self.active_speed_bits.store(bits, Ordering::Release);
        }
    }

    /// Reads the target playback speed multiplier for newly produced audio.
    #[inline]
    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed_bits.load(Ordering::Acquire))
    }

    /// Reads the playback speed multiplier of the audio chunk currently draining to WASAPI.
    #[inline]
    pub fn active_speed(&self) -> f32 {
        f32::from_bits(self.active_speed_bits.load(Ordering::Acquire)).max(0.01)
    }

    /// Advances the expected seek generation and invalidates queued audio + stale PTS so
    /// in-flight pre-seek decoder pushes can never overwrite the audio clock.
    pub fn set_seek_generation(&self, generation: SeekGeneration) {
        self.seek_generation
            .store(generation.as_u64(), Ordering::Release);
        self.request_flush();
    }

    /// Returns the currently armed seek generation (`0` / `INITIAL` when unfiltered).
    pub fn seek_generation(&self) -> SeekGeneration {
        SeekGeneration::new(self.seek_generation.load(Ordering::Acquire))
    }

    /// Signals the real-time consumer to discard queued samples immediately (lock-free seek flush)
    /// and invalidates `written_pts_us` until fresh post-flush audio arrives.
    pub fn request_flush(&self) {
        self.flush_generation.fetch_add(1, Ordering::AcqRel);
        self.queued_frames.store(0, Ordering::Release);
        self.queued_media_us.store(0, Ordering::Release);
        self.written_pts_us.store(NO_WRITTEN_PTS, Ordering::Release);
        self.active_speed_bits
            .store(self.speed_bits.load(Ordering::Acquire), Ordering::Release);
    }

    /// Updates the reported hardware/driver audio output latency in microseconds.
    pub fn set_device_latency_us(&self, latency_us: i64) {
        self.device_latency_us
            .store(latency_us.max(0), Ordering::Release);
    }

    /// Latest reported audio output device latency in microseconds (wall-clock audio time).
    pub fn device_latency_us(&self) -> i64 {
        self.device_latency_us.load(Ordering::Acquire)
    }

    /// Returns `true` when at least one valid post-flush audio chunk has written its PTS.
    pub fn has_valid_pts(&self) -> bool {
        self.written_pts_us.load(Ordering::Acquire) >= 0
    }

    /// PTS of the latest audio frame pushed into the ring buffer (media microseconds, `0` when unset).
    pub fn written_pts_us(&self) -> i64 {
        self.written_pts_us.load(Ordering::Acquire).max(0)
    }

    /// Number of interleaved frames currently queued in the ring buffer.
    pub fn queued_frames(&self) -> usize {
        self.queued_frames.load(Ordering::Acquire)
    }

    /// Total real-time underrun events where the consumer had to zero-fill missing samples.
    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Acquire)
    }

    /// Exact media-time duration (in microseconds) of audio still buffered in the ring, summing
    /// each queued chunk at the playback speed that produced it.
    pub fn buffered_duration_us(&self) -> i64 {
        self.queued_media_us.load(Ordering::Acquire).max(0)
    }

    /// Updates a [`MasterClock`] from the current audio ring state and speed-scaled hardware latency.
    ///
    /// No-ops safely when no valid post-flush audio PTS has been written yet.
    pub fn sync_master_clock(&self, clock: &mut MasterClock, monotonic_now_us: i64) {
        let raw_written = self.written_pts_us.load(Ordering::Acquire);
        if raw_written < 0 {
            return;
        }
        let buffered = self.buffered_duration_us();
        let active_speed = self.active_speed();
        let scaled_latency =
            ((self.device_latency_us() as f64) * f64::from(active_speed)).round() as i64;
        clock.set_speed(PlaybackSpeed::new(active_speed), monotonic_now_us);
        clock.update_audio_clock(raw_written, buffered, scaled_latency, monotonic_now_us);
    }
}

/// Producer endpoint owned by the audio decode/DSP thread.
pub struct AudioRingProducer {
    producer: Producer<f32>,
    stamp_producer: Producer<AudioChunkStamp>,
    shared: Arc<AudioClockShared>,
    channels: usize,
    capacity_frames: usize,
}

impl AudioRingProducer {
    /// Writes as many frame-aligned interleaved `f32` samples as fit without blocking or allocating.
    ///
    /// `end_pts_us` is the media timestamp at the end of `samples`. Returns the number of frames
    /// actually written (caller should retry remaining frames on backpressure).
    pub fn push_interleaved(&mut self, samples: &[f32], end_pts_us: i64) -> usize {
        let speed = PlaybackSpeed::new(self.shared.speed());
        self.push_interleaved_inner(samples, end_pts_us, speed, None)
    }

    /// Generation-fenced variant of [`Self::push_interleaved`] that tags the chunk with the exact
    /// [`PlaybackSpeed`] used by the DSP stage and silently rejects stale pre-seek generations.
    pub fn push_interleaved_for_generation(
        &mut self,
        samples: &[f32],
        end_pts_us: i64,
        chunk_speed: PlaybackSpeed,
        generation: SeekGeneration,
    ) -> usize {
        self.push_interleaved_inner(samples, end_pts_us, chunk_speed, Some(generation))
    }

    fn push_interleaved_inner(
        &mut self,
        samples: &[f32],
        end_pts_us: i64,
        chunk_speed: PlaybackSpeed,
        generation: Option<SeekGeneration>,
    ) -> usize {
        if self.channels == 0 || samples.len() < self.channels {
            return 0;
        }
        if let Some(seek_gen) = generation {
            let expected = self.shared.seek_generation.load(Ordering::Acquire);
            if expected != 0 && expected != seek_gen.as_u64() {
                return 0;
            }
        }
        if self.stamp_producer.slots() == 0 {
            return 0;
        }

        let flush_before = self.shared.flush_generation.load(Ordering::Acquire);
        let total_frames = samples.len() / self.channels;
        let free_frames = self.producer.slots() / self.channels;
        let frames_to_write = total_frames.min(free_frames);
        if frames_to_write == 0 {
            return 0;
        }

        let samples_to_write = frames_to_write * self.channels;
        if let Ok(chunk) = self.producer.write_chunk_uninit(samples_to_write) {
            chunk.fill_from_iter(samples[..samples_to_write].iter().copied());
        } else {
            return 0;
        }

        let rate = self.shared.sample_rate.load(Ordering::Acquire).max(1) as f64;
        let speed_f32 = chunk_speed.as_f32().max(0.01);
        let speed_f64 = f64::from(speed_f32);
        let chunk_media_us =
            ((frames_to_write as f64 / rate) * 1_000_000.0 * speed_f64).round() as i64;
        let _ = self.stamp_producer.push(AudioChunkStamp {
            frames: frames_to_write as u32,
            media_us: chunk_media_us,
            speed: speed_f32,
            flush_gen: flush_before,
        });

        // Guard against a concurrent seek/flush racing between writing samples and publishing PTS.
        if self.shared.flush_generation.load(Ordering::Acquire) != flush_before {
            return 0;
        }
        if let Some(seek_gen) = generation {
            let expected = self.shared.seek_generation.load(Ordering::Acquire);
            if expected != 0 && expected != seek_gen.as_u64() {
                return 0;
            }
        }

        let prev_queued = self
            .shared
            .queued_frames
            .fetch_add(frames_to_write, Ordering::AcqRel);
        if prev_queued == 0 {
            self.shared
                .active_speed_bits
                .store(speed_f32.to_bits(), Ordering::Release);
        }
        self.shared
            .queued_media_us
            .fetch_add(chunk_media_us, Ordering::AcqRel);
        // Scale end PTS proportionally if only a partial slice fit due to backpressure.
        let written_end_pts = if frames_to_write == total_frames {
            end_pts_us
        } else {
            let remaining_frames = (total_frames - frames_to_write) as f64;
            let remaining_us = ((remaining_frames / rate) * 1_000_000.0 * speed_f64).round() as i64;
            end_pts_us.saturating_sub(remaining_us).max(0)
        };
        self.shared
            .written_pts_us
            .store(written_end_pts.max(0), Ordering::Release);
        frames_to_write
    }

    /// Free capacity currently available in frames.
    pub fn available_frames(&self) -> usize {
        self.producer.slots() / self.channels.max(1)
    }

    /// Total capacity of the ring buffer in frames.
    pub const fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    /// Requests a lock-free flush of queued audio on the consumer side.
    pub fn request_flush(&self) {
        self.shared.request_flush();
    }

    /// Returns a handle to the lock-free shared audio clock state.
    pub fn shared(&self) -> &Arc<AudioClockShared> {
        &self.shared
    }
}

/// Real-time consumer endpoint owned exclusively by the WASAPI audio render thread.
pub struct AudioRingConsumer {
    consumer: Consumer<f32>,
    stamp_consumer: Consumer<AudioChunkStamp>,
    pending_stamp: Option<(AudioChunkStamp, u32, i64)>,
    shared: Arc<AudioClockShared>,
    channels: usize,
    seen_flush_gen: u64,
}

impl AudioRingConsumer {
    /// Drains any pending stale samples and chunk metadata if a flush was requested since the last
    /// render cycle. Real-time safe: zero heap allocations, zero locks.
    pub fn drain_if_flushed(&mut self) -> bool {
        let flush_gen = self.shared.flush_generation.load(Ordering::Acquire);
        if flush_gen == self.seen_flush_gen {
            return false;
        }
        self.seen_flush_gen = flush_gen;
        let stale = self.consumer.slots();
        if stale > 0
            && let Ok(chunk) = self.consumer.read_chunk(stale)
        {
            chunk.commit_all();
        }
        let stale_stamps = self.stamp_consumer.slots();
        if stale_stamps > 0
            && let Ok(chunk) = self.stamp_consumer.read_chunk(stale_stamps)
        {
            chunk.commit_all();
        }
        self.pending_stamp = None;
        self.shared.queued_frames.store(0, Ordering::Release);
        self.shared.queued_media_us.store(0, Ordering::Release);
        true
    }

    /// Reads interleaved `f32` samples into `out`, applying lock-free linear gain and zero-filling
    /// any underrun tail. Never allocates and never locks.
    ///
    /// Returns the number of real audio frames read (excluding zero-filled underrun frames).
    pub fn read_into_interleaved(&mut self, out: &mut [f32]) -> usize {
        if self.drain_if_flushed() {
            out.fill(0.0);
            return 0;
        }

        if self.channels == 0 || out.len() < self.channels {
            out.fill(0.0);
            return 0;
        }

        let requested_frames = out.len() / self.channels;
        let available_frames = self.consumer.slots() / self.channels;
        let frames_to_read = requested_frames.min(available_frames);
        let gain = self.shared.effective_gain();

        if frames_to_read > 0 {
            let samples_to_read = frames_to_read * self.channels;
            if let Ok(chunk) = self.consumer.read_chunk(samples_to_read) {
                let (first, second) = chunk.as_slices();
                let mut dst = 0usize;
                for &sample in first {
                    out[dst] = sample * gain;
                    dst += 1;
                }
                for &sample in second {
                    out[dst] = sample * gain;
                    dst += 1;
                }
                chunk.commit_all();
            }

            let consumed_media_us = self.consume_stamps(frames_to_read as u32);
            // Saturating subtract protects against a concurrent flush zeroing counters.
            let _ = self.shared.queued_frames.fetch_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |cur| Some(cur.saturating_sub(frames_to_read)),
            );
            let _ = self.shared.queued_media_us.fetch_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |cur| Some(cur.saturating_sub(consumed_media_us).max(0)),
            );
        }

        let written_samples = frames_to_read * self.channels;
        if written_samples < out.len() {
            out[written_samples..].fill(0.0);
            if frames_to_read < requested_frames {
                self.shared.underrun_count.fetch_add(1, Ordering::Relaxed);
            }
        }
        frames_to_read
    }

    fn consume_stamps(&mut self, mut frames_left: u32) -> i64 {
        let mut consumed_media_us = 0i64;
        while frames_left > 0 {
            if self.pending_stamp.is_none() {
                while let Ok(stamp) = self.stamp_consumer.pop() {
                    if stamp.flush_gen < self.seen_flush_gen || stamp.frames == 0 {
                        continue;
                    }
                    self.pending_stamp = Some((stamp, stamp.frames, stamp.media_us));
                    break;
                }
            }
            let Some((stamp, mut rem_frames, mut rem_media_us)) = self.pending_stamp else {
                // Fallback if a racing flush dropped a stamp while samples remained.
                let rate = self.shared.sample_rate.load(Ordering::Acquire).max(1) as f64;
                let speed = f64::from(self.shared.active_speed());
                consumed_media_us = consumed_media_us.saturating_add(
                    ((f64::from(frames_left) / rate) * 1_000_000.0 * speed).round() as i64,
                );
                break;
            };

            self.shared
                .active_speed_bits
                .store(stamp.speed.to_bits(), Ordering::Release);

            let take = frames_left.min(rem_frames);
            if take == rem_frames {
                consumed_media_us = consumed_media_us.saturating_add(rem_media_us);
                self.pending_stamp = None;
            } else {
                let part = ((rem_media_us as f64) * (f64::from(take) / f64::from(rem_frames)))
                    .round() as i64;
                let part_clamped = part.clamp(0, rem_media_us);
                consumed_media_us = consumed_media_us.saturating_add(part_clamped);
                rem_frames -= take;
                rem_media_us -= part_clamped;
                self.pending_stamp = Some((stamp, rem_frames, rem_media_us));
            }
            frames_left -= take;
        }
        consumed_media_us
    }

    /// Updates reported hardware latency in microseconds.
    pub fn set_device_latency_us(&self, latency_us: i64) {
        self.shared.set_device_latency_us(latency_us);
    }

    /// Returns a handle to the shared lock-free clock state.
    pub fn shared(&self) -> &Arc<AudioClockShared> {
        &self.shared
    }
}

/// Creates a lock-free SPSC audio ring buffer sized for `capacity_ms` milliseconds of `format`.
pub fn audio_ring_channel(
    format: AudioFormat,
    capacity_ms: u32,
) -> (AudioRingProducer, AudioRingConsumer, Arc<AudioClockShared>) {
    let channels = usize::from(format.channels.max(1));
    let rate = u64::from(format.sample_rate.max(1));
    let cap_ms = u64::from(capacity_ms.max(20));
    let capacity_frames = ((rate * cap_ms) / 1_000).max(256) as usize;
    let capacity_samples = capacity_frames.saturating_mul(channels);

    let (producer, consumer) = RingBuffer::<f32>::new(capacity_samples);
    let (stamp_producer, stamp_consumer) = RingBuffer::<AudioChunkStamp>::new(STAMP_RING_CAPACITY);
    let shared = Arc::new(AudioClockShared::new(format));
    (
        AudioRingProducer {
            producer,
            stamp_producer,
            shared: Arc::clone(&shared),
            channels,
            capacity_frames,
        },
        AudioRingConsumer {
            consumer,
            stamp_consumer,
            pending_stamp: None,
            shared: Arc::clone(&shared),
            channels,
            seen_flush_gen: 0,
        },
        shared,
    )
}

#[cfg(test)]
mod tests {
    use media_core::SyncSource;

    use super::*;

    #[test]
    fn spsc_backpressure_gain_mute_and_underrun_zero_fill() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut prod, mut cons, shared) = audio_ring_channel(fmt, 40);
        let cap = prod.capacity_frames();
        assert_eq!(cap, 1_920);

        // Push more than capacity -> bounded cleanly without allocating or panicking.
        let oversized = vec![1.0f32; (cap + 500) * 2];
        let written = prod.push_interleaved(&oversized, 100_000);
        assert_eq!(written, cap);
        assert_eq!(prod.available_frames(), 0);
        assert_eq!(shared.queued_frames(), cap);

        // Half gain scales samples cleanly.
        shared.set_gain(Volume::new(0.5), false);
        let mut out = vec![0.0f32; 500 * 2];
        assert_eq!(cons.read_into_interleaved(&mut out), 500);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
        assert_eq!(shared.underrun_count(), 0);

        // Muting outputs zero while draining remaining frames, plus zero-fills underrun tail.
        shared.set_gain(Volume::FULL, true);
        let mut drain = vec![9.0f32; 2_000 * 2];
        let read_real = cons.read_into_interleaved(&mut drain);
        assert_eq!(read_real, cap - 500);
        assert!(drain.iter().all(|&s| s == 0.0));
        assert_eq!(shared.underrun_count(), 1);
        assert_eq!(shared.queued_frames(), 0);
    }

    #[test]
    fn lock_free_flush_drops_stale_samples_and_resets_queued_frames() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut prod, mut cons, shared) = audio_ring_channel(fmt, 100);
        let stale = vec![0.75f32; 1_000 * 2];
        assert_eq!(prod.push_interleaved(&stale, 2_000_000), 1_000);
        assert_eq!(shared.queued_frames(), 1_000);

        prod.request_flush();
        let mut out = vec![1.0f32; 256 * 2];
        assert_eq!(cons.read_into_interleaved(&mut out), 0);
        assert!(out.iter().all(|&s| s == 0.0));
        assert_eq!(shared.queued_frames(), 0);

        // Post-seek samples flow normally immediately after flush.
        let fresh = vec![0.25f32; 128 * 2];
        assert_eq!(prod.push_interleaved(&fresh, 10_000_000), 128);
        let mut post = vec![0.0f32; 128 * 2];
        assert_eq!(cons.read_into_interleaved(&mut post), 128);
        assert!(post.iter().all(|&s| (s - 0.25).abs() < 1e-6));
    }

    #[test]
    fn master_clock_bridge_subtracts_ring_backlog_and_speed_scaled_device_latency() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut prod, mut cons, shared) = audio_ring_channel(fmt, 250);
        // Push exactly 100 ms (4800 frames) at 1.0x ending at 5.0 s media time.
        let samples = vec![0.0f32; 4_800 * 2];
        assert_eq!(prod.push_interleaved(&samples, 5_000_000), 4_800);
        cons.set_device_latency_us(25_000);

        let mut clock = MasterClock::new(SyncSource::AudioMaster);
        clock.set_paused(false, 1_000_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        // Audible PTS = 5_000_000 - 100_000 (ring) - 25_000 (WASAPI) = 4_875_000 us.
        assert_eq!(clock.snapshot(1_000_000).pts_us, 4_875_000);

        // Switching to 2.0x while 1.0x audio is still queued must NOT jump the clock backward.
        shared.set_speed(PlaybackSpeed::new(2.0));
        assert_eq!(shared.buffered_duration_us(), 100_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        assert_eq!(clock.snapshot(1_000_000).pts_us, 4_875_000);

        // Push 100 ms of new 2.0x audio (200 ms media time) behind the existing 1.0x chunk.
        assert_eq!(prod.push_interleaved(&samples, 5_200_000), 4_800);
        assert_eq!(shared.buffered_duration_us(), 300_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        // Still anchored to 4_875_000 while 1.0x chunk is at the front of the ring!
        assert_eq!(clock.snapshot(1_000_000).pts_us, 4_875_000);

        // Drain half of the 1.0x chunk (50 ms wall = 50 ms media): active speed stays 1.0x.
        let mut out = vec![0.0f32; 2_400 * 2];
        assert_eq!(cons.read_into_interleaved(&mut out), 2_400);
        assert_eq!(shared.buffered_duration_us(), 250_000);
        shared.sync_master_clock(&mut clock, 1_050_000);
        assert_eq!(clock.snapshot(1_050_000).pts_us, 4_925_000);

        // Drain the rest of the 1.0x chunk, then start consuming the 2.0x chunk (50 ms wall = 100 ms media).
        assert_eq!(cons.read_into_interleaved(&mut out), 2_400);
        assert_eq!(shared.buffered_duration_us(), 200_000);
        assert_eq!(cons.read_into_interleaved(&mut out), 2_400);
        assert_eq!(shared.buffered_duration_us(), 100_000);
        assert!((shared.active_speed() - 2.0).abs() < 1e-4);
        // At 2.0x active speed, 25 ms WASAPI latency = 50 ms media -> 5_200_000 - 100_000 - 50_000.
        shared.sync_master_clock(&mut clock, 1_150_000);
        assert_eq!(clock.snapshot(1_150_000).pts_us, 5_050_000);
    }

    #[test]
    fn seek_generation_and_flush_invalidate_stale_pts_and_reject_old_pushes() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut prod, mut cons, shared) = audio_ring_channel(fmt, 120);
        assert!(!shared.has_valid_pts());

        let gen1 = SeekGeneration::new(1);
        let gen2 = SeekGeneration::new(2);
        shared.set_seek_generation(gen1);
        assert!(!shared.has_valid_pts());

        let chunk = vec![0.25f32; 960 * 2];
        assert_eq!(
            prod.push_interleaved_for_generation(&chunk, 120_000_000, PlaybackSpeed::NORMAL, gen1),
            960
        );
        assert!(shared.has_valid_pts());
        assert_eq!(shared.written_pts_us(), 120_000_000);

        // Backward seek to 30 s advances seek generation -> invalidates stale 120 s PTS.
        shared.set_seek_generation(gen2);
        assert!(!shared.has_valid_pts());
        assert_eq!(shared.queued_frames(), 0);
        assert_eq!(shared.buffered_duration_us(), 0);

        // Syncing MasterClock right after flush must NOT overwrite the seek target!
        let mut clock = MasterClock::new(SyncSource::AudioMaster);
        clock.reset_for_seek(30_000_000, 1_000_000);
        clock.set_paused(false, 1_000_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        assert_eq!(clock.snapshot(1_000_000).pts_us, 30_000_000);

        // In-flight old-generation push from the audio thread is rejected cleanly.
        assert_eq!(
            prod.push_interleaved_for_generation(&chunk, 120_020_000, PlaybackSpeed::NORMAL, gen1),
            0
        );
        assert!(!shared.has_valid_pts());

        // Consumer drains stale samples and fresh gen2 audio flows normally.
        assert!(cons.drain_if_flushed());
        assert_eq!(
            prod.push_interleaved_for_generation(&chunk, 30_020_000, PlaybackSpeed::NORMAL, gen2),
            960
        );
        assert!(shared.has_valid_pts());
        assert_eq!(shared.written_pts_us(), 30_020_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        assert_eq!(clock.snapshot(1_000_000).pts_us, 30_000_000);
    }
}
