//! Lock-free SPSC audio ring buffer and [`media_core::MasterClock`] synchronization bridge.
//!
//! The consumer side ([`AudioRingConsumer`]) is strictly real-time safe: zero heap allocations,
//! zero mutexes, and zero blocking I/O inside the audio render callback.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use media_core::{AudioFormat, MasterClock, PlaybackSpeed, Volume};
use rtrb::{Consumer, Producer, RingBuffer};

/// Default ring buffer capacity in milliseconds (250 ms balances jitter immunity and seek latency).
pub const DEFAULT_RING_CAPACITY_MS: u32 = 250;

/// Lock-free telemetry and control state shared across decoder, real-time audio thread, and clock.
pub struct AudioClockShared {
    written_pts_us: AtomicI64,
    queued_frames: AtomicUsize,
    device_latency_us: AtomicI64,
    underrun_count: AtomicU64,
    flush_generation: AtomicU64,
    sample_rate: AtomicU32,
    channels: AtomicU16,
    gain_bits: AtomicU32,
    speed_bits: AtomicU32,
}

impl AudioClockShared {
    fn new(format: AudioFormat) -> Self {
        Self {
            written_pts_us: AtomicI64::new(0),
            queued_frames: AtomicUsize::new(0),
            device_latency_us: AtomicI64::new(0),
            underrun_count: AtomicU64::new(0),
            flush_generation: AtomicU64::new(0),
            sample_rate: AtomicU32::new(format.sample_rate.max(1)),
            channels: AtomicU16::new(format.channels.max(1)),
            gain_bits: AtomicU32::new(Volume::FULL.as_f32().to_bits()),
            speed_bits: AtomicU32::new(PlaybackSpeed::NORMAL.as_f32().to_bits()),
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

    /// Updates playback speed so queued audio duration converts accurately to media microseconds.
    pub fn set_speed(&self, speed: PlaybackSpeed) {
        self.speed_bits
            .store(speed.as_f32().to_bits(), Ordering::Release);
    }

    /// Reads the current playback speed multiplier.
    #[inline]
    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed_bits.load(Ordering::Acquire))
    }

    /// Signals the real-time consumer to discard queued samples immediately (lock-free seek flush).
    pub fn request_flush(&self) {
        self.flush_generation.fetch_add(1, Ordering::AcqRel);
        self.queued_frames.store(0, Ordering::Release);
    }

    /// Updates the reported hardware/driver audio output latency in microseconds.
    pub fn set_device_latency_us(&self, latency_us: i64) {
        self.device_latency_us
            .store(latency_us.max(0), Ordering::Release);
    }

    /// Latest reported audio output device latency in microseconds.
    pub fn device_latency_us(&self) -> i64 {
        self.device_latency_us.load(Ordering::Acquire)
    }

    /// PTS of the latest audio frame pushed into the ring buffer (media microseconds).
    pub fn written_pts_us(&self) -> i64 {
        self.written_pts_us.load(Ordering::Acquire)
    }

    /// Number of interleaved frames currently queued in the ring buffer.
    pub fn queued_frames(&self) -> usize {
        self.queued_frames.load(Ordering::Acquire)
    }

    /// Total real-time underrun events where the consumer had to zero-fill missing samples.
    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Acquire)
    }

    /// Estimated media-time duration (in microseconds) of audio still buffered in the ring.
    pub fn buffered_duration_us(&self) -> i64 {
        let frames = self.queued_frames.load(Ordering::Acquire) as f64;
        let rate = self.sample_rate.load(Ordering::Acquire).max(1) as f64;
        let speed = f64::from(self.speed()).max(0.01);
        ((frames / rate) * 1_000_000.0 * speed).round() as i64
    }

    /// Updates a [`MasterClock`] from the current audio ring state and reported hardware latency.
    pub fn sync_master_clock(&self, clock: &mut MasterClock, monotonic_now_us: i64) {
        let written = self.written_pts_us();
        let buffered = self.buffered_duration_us();
        let latency = self.device_latency_us();
        clock.update_audio_clock(written, buffered, latency, monotonic_now_us);
    }
}

/// Producer endpoint owned by the audio decode/DSP thread.
pub struct AudioRingProducer {
    producer: Producer<f32>,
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
        if self.channels == 0 || samples.len() < self.channels {
            return 0;
        }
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

        self.shared
            .queued_frames
            .fetch_add(frames_to_write, Ordering::AcqRel);
        // Scale end PTS proportionally if only a partial slice fit due to backpressure.
        let written_end_pts = if frames_to_write == total_frames {
            end_pts_us
        } else {
            let rate = self.shared.sample_rate.load(Ordering::Acquire).max(1) as f64;
            let speed = f64::from(self.shared.speed()).max(0.01);
            let remaining_frames = (total_frames - frames_to_write) as f64;
            let remaining_us = ((remaining_frames / rate) * 1_000_000.0 * speed).round() as i64;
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
    shared: Arc<AudioClockShared>,
    channels: usize,
    seen_flush_gen: u64,
}

impl AudioRingConsumer {
    /// Reads interleaved `f32` samples into `out`, applying lock-free linear gain and zero-filling
    /// any underrun tail. Never allocates and never locks.
    ///
    /// Returns the number of real audio frames read (excluding zero-filled underrun frames).
    pub fn read_into_interleaved(&mut self, out: &mut [f32]) -> usize {
        let flush_gen = self.shared.flush_generation.load(Ordering::Acquire);
        if flush_gen != self.seen_flush_gen {
            self.seen_flush_gen = flush_gen;
            let stale = self.consumer.slots();
            if stale > 0
                && let Ok(chunk) = self.consumer.read_chunk(stale)
            {
                chunk.commit_all();
            }
            self.shared.queued_frames.store(0, Ordering::Release);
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
            // Saturating subtract protects against a concurrent flush zeroing `queued_frames`.
            let _ = self.shared.queued_frames.fetch_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |cur| Some(cur.saturating_sub(frames_to_read)),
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
    let shared = Arc::new(AudioClockShared::new(format));
    (
        AudioRingProducer {
            producer,
            shared: Arc::clone(&shared),
            channels,
            capacity_frames,
        },
        AudioRingConsumer {
            consumer,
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
    fn master_clock_bridge_subtracts_ring_backlog_and_device_latency() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut prod, cons, shared) = audio_ring_channel(fmt, 250);
        // Push exactly 100 ms (4800 frames) ending at 5.0 s media time.
        let samples = vec![0.0f32; 4_800 * 2];
        assert_eq!(prod.push_interleaved(&samples, 5_000_000), 4_800);
        cons.set_device_latency_us(25_000);

        let mut clock = MasterClock::new(SyncSource::AudioMaster);
        clock.set_paused(false, 1_000_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        // Audible PTS = 5_000_000 - 100_000 (ring) - 25_000 (WASAPI) = 4_875_000 us.
        assert_eq!(clock.snapshot(1_000_000).pts_us, 4_875_000);

        // At 2.0x speed, 100 ms of output samples correspond to 200 ms of media time.
        shared.set_speed(PlaybackSpeed::new(2.0));
        assert_eq!(shared.buffered_duration_us(), 200_000);
        shared.sync_master_clock(&mut clock, 1_000_000);
        assert_eq!(clock.snapshot(1_000_000).pts_us, 4_775_000);
    }
}
