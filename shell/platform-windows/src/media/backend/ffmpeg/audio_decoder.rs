//! FFmpeg audio decoder feeding the [`crate::media::AudioDspPipeline`] and lock-free
//! [`crate::media::AudioRingProducer`] for real-time WASAPI playback.

#![allow(dead_code)]

use std::ffi::c_int;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use media_core::{AudioFormat, MediaError, PlaybackSpeed, SeekGeneration};

use super::ffi::{AVCodecParameters, AVRational, FfmpegApi};
use super::wrappers::{
    AudioResampler, AvFrame, AvPacket, CodecContext, ReceiveStatus, rescale_to_us,
};
use crate::media::audio_dsp::AudioDspPipeline;
use crate::media::audio_ring::AudioRingProducer;

/// Short sleep used when the SPSC audio ring buffer is full (backpressure).
const RING_BACKPRESSURE_SLEEP: Duration = Duration::from_millis(4);

/// Key identifying the active `SwrContext` input parameters so mid-stream format changes
/// (such as AAC SBR / HE-AAC doubling sample rate after frame 0) recreate the resampler cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SwrInputKey {
    sample_rate: u32,
    channels: i32,
    sample_fmt: c_int,
}

/// Decodes compressed audio packets into interleaved `f32`, applies pitch-preserving speed /
/// drift DSP, and pushes frames into [`AudioRingProducer`].
pub(crate) struct AudioDecoder {
    api: Arc<FfmpegApi>,
    codec: CodecContext,
    time_base: AVRational,
    output_format: AudioFormat,
    swr: Option<(SwrInputKey, AudioResampler)>,
    dsp: AudioDspPipeline,
    swr_buf: Vec<f32>,
    dsp_buf: Vec<f32>,
    last_pts_us: i64,
    seek_preroll_target_us: Option<i64>,
    preroll_skipped: usize,
}

// SAFETY: Owned exclusively by the session's audio decode worker thread.
unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    /// Opens an FFmpeg audio decoder outputting interleaved `f32` at `output_format`.
    pub(crate) fn open(
        api: Arc<FfmpegApi>,
        codecpar: *const AVCodecParameters,
        time_base: AVRational,
        output_format: AudioFormat,
    ) -> Result<Self, MediaError> {
        let codec = CodecContext::open(Arc::clone(&api), codecpar, None, 1)?;
        let dsp = AudioDspPipeline::new(
            output_format.sample_rate,
            output_format.sample_rate,
            output_format.channels,
        )?;
        Ok(Self {
            api,
            codec,
            time_base,
            output_format,
            swr: None,
            dsp,
            swr_buf: Vec::new(),
            dsp_buf: Vec::new(),
            last_pts_us: 0,
            seek_preroll_target_us: None,
            preroll_skipped: 0,
        })
    }

    pub(crate) fn set_speed(&mut self, speed: PlaybackSpeed) {
        self.dsp.set_speed(speed);
    }

    pub(crate) fn set_drift_ratio(&mut self, relative_ratio: f64) {
        self.dsp.set_drift_ratio(relative_ratio);
    }

    /// Flushes codec buffers and DSP history after a seek, optionally discarding decoded pre-roll
    /// audio frames strictly preceding `seek_target_us`.
    pub(crate) fn flush(&mut self, seek_target_us: Option<i64>) {
        self.codec.flush();
        self.dsp.reset();
        self.swr_buf.clear();
        self.dsp_buf.clear();
        self.seek_preroll_target_us = seek_target_us;
        self.preroll_skipped = 0;
    }

    /// Decodes one compressed packet (or `None` on EOF to drain decoder + DSP tail) and pushes
    /// resulting frames into `producer` while polling `should_abort` on backpressure.
    ///
    /// Returns `Ok(true)` once EOF draining completes.
    pub(crate) fn decode_packet(
        &mut self,
        packet: Option<&AvPacket>,
        producer: &mut AudioRingProducer,
        generation: SeekGeneration,
        should_abort: impl Fn() -> bool,
    ) -> Result<bool, MediaError> {
        let _ = self.codec.send_packet(packet)?;

        loop {
            if should_abort() {
                return Ok(false);
            }
            let mut frame = AvFrame::new(Arc::clone(&self.api))?;
            match self.codec.receive_frame(&mut frame)? {
                ReceiveStatus::FrameReady => {
                    self.process_decoded_frame(&frame, producer, generation, &should_abort)?;
                }
                ReceiveStatus::NeedMoreInput => return Ok(false),
                ReceiveStatus::EndOfStream => {
                    self.dsp_buf.clear();
                    self.dsp.drain(&mut self.dsp_buf)?;
                    if !self.dsp_buf.is_empty() {
                        push_with_backpressure(
                            producer,
                            &self.dsp_buf,
                            self.output_format.channels as usize,
                            self.last_pts_us,
                            self.dsp.speed(),
                            generation,
                            &should_abort,
                        );
                    }
                    return Ok(true);
                }
            }
        }
    }

    fn process_decoded_frame(
        &mut self,
        frame: &AvFrame,
        producer: &mut AudioRingProducer,
        generation: SeekGeneration,
        should_abort: &impl Fn() -> bool,
    ) -> Result<(), MediaError> {
        let nb_samples = frame.nb_samples();
        if nb_samples == 0 {
            return Ok(());
        }

        let in_rate = frame.sample_rate().max(1);
        let in_layout = frame.channel_layout();
        let in_fmt = frame.format();
        let key = SwrInputKey {
            sample_rate: in_rate,
            channels: in_layout.nb_channels.max(1),
            sample_fmt: in_fmt,
        };

        let needs_swr = match &self.swr {
            Some((existing, _)) => *existing != key,
            None => true,
        };
        if needs_swr {
            let resampler = AudioResampler::new(
                Arc::clone(&self.api),
                in_layout,
                in_fmt,
                in_rate,
                self.output_format.channels,
                self.output_format.sample_rate,
            )?;
            self.swr = Some((key, resampler));
        }

        let start_pts_us = rescale_to_us(frame.best_effort_timestamp(), self.time_base)
            .unwrap_or(self.last_pts_us);
        let frame_dur_us = ((nb_samples as u64 * 1_000_000) / u64::from(in_rate)) as i64;
        let raw_end_pts_us = start_pts_us.saturating_add(frame_dur_us);
        self.last_pts_us = raw_end_pts_us;

        if let Some(target_us) = self.seek_preroll_target_us {
            if raw_end_pts_us <= target_us && self.preroll_skipped < 512 {
                self.preroll_skipped += 1;
                return Ok(());
            }
            self.seek_preroll_target_us = None;
            self.preroll_skipped = 0;
        }

        self.swr_buf.clear();
        if let Some((_, swr)) = self.swr.as_mut() {
            swr.convert(frame, &mut self.swr_buf)?;
        }
        if self.swr_buf.is_empty() {
            return Ok(());
        }

        self.dsp_buf.clear();
        self.dsp.process(&self.swr_buf, &mut self.dsp_buf)?;
        if !self.dsp_buf.is_empty() {
            let end_pts_us = raw_end_pts_us
                .saturating_sub(self.dsp.buffered_input_duration_us())
                .max(0);
            push_with_backpressure(
                producer,
                &self.dsp_buf,
                usize::from(self.output_format.channels.max(1)),
                end_pts_us,
                self.dsp.speed(),
                generation,
                should_abort,
            );
        }
        Ok(())
    }
}

/// Pushes an entire interleaved slice into `producer`, waiting cleanly on backpressure until
/// space opens or `should_abort()` signals a seek, pause, or close.
pub(crate) fn push_with_backpressure(
    producer: &mut AudioRingProducer,
    interleaved: &[f32],
    channels: usize,
    end_pts_us: i64,
    chunk_speed: PlaybackSpeed,
    generation: SeekGeneration,
    should_abort: &impl Fn() -> bool,
) -> usize {
    if channels == 0 || interleaved.len() < channels {
        return 0;
    }
    let total_frames = interleaved.len() / channels;
    let mut offset_frames = 0usize;
    while offset_frames < total_frames {
        if should_abort() {
            break;
        }
        let slice = &interleaved[offset_frames * channels..total_frames * channels];
        let written =
            producer.push_interleaved_for_generation(slice, end_pts_us, chunk_speed, generation);
        if written > 0 {
            offset_frames += written;
        } else {
            thread::sleep(RING_BACKPRESSURE_SLEEP);
        }
    }
    offset_frames
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::media::audio_ring::audio_ring_channel;

    #[test]
    fn push_with_backpressure_streams_across_full_ring_and_aborts_cleanly() {
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        // Small 20 ms ring (960 frames) forces backpressure when pushing 2_400 frames.
        let (mut prod, mut cons, _shared) = audio_ring_channel(fmt, 20);
        let total_frames = 2_400usize;
        let payload = vec![0.5f32; total_frames * 2];

        let consumer = thread::spawn(move || {
            let mut received = 0usize;
            let mut scratch = vec![0.0f32; 256 * 2];
            while received < total_frames {
                let got = cons.read_into_interleaved(&mut scratch);
                if got > 0 {
                    received += got;
                } else {
                    thread::sleep(Duration::from_millis(2));
                }
            }
            received
        });

        let written = push_with_backpressure(
            &mut prod,
            &payload,
            2,
            50_000,
            PlaybackSpeed::NORMAL,
            SeekGeneration::INITIAL,
            &|| false,
        );
        assert_eq!(written, total_frames);
        assert_eq!(consumer.join().unwrap(), total_frames);

        // Edge cases: zero channels or undersized slice return 0 immediately.
        assert_eq!(
            push_with_backpressure(
                &mut prod,
                &payload,
                0,
                0,
                PlaybackSpeed::NORMAL,
                SeekGeneration::INITIAL,
                &|| false
            ),
            0
        );
        assert_eq!(
            push_with_backpressure(
                &mut prod,
                &[0.1],
                2,
                0,
                PlaybackSpeed::NORMAL,
                SeekGeneration::INITIAL,
                &|| false
            ),
            0
        );

        // Full ring with abort flag terminates promptly without hanging.
        let (mut full_prod, _held_cons, _) = audio_ring_channel(fmt, 20);
        let abort = Arc::new(AtomicBool::new(false));
        let abort_trigger = Arc::clone(&abort);
        let canceler = thread::spawn(move || {
            thread::sleep(Duration::from_millis(25));
            abort_trigger.store(true, Ordering::Release);
        });
        let partial = push_with_backpressure(
            &mut full_prod,
            &payload,
            2,
            50_000,
            PlaybackSpeed::NORMAL,
            SeekGeneration::INITIAL,
            &|| abort.load(Ordering::Acquire),
        );
        canceler.join().unwrap();
        assert!(partial < total_frames);
        assert_eq!(partial, full_prod.capacity_frames());
    }
}
