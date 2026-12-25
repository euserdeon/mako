//! Audio DSP pipeline separating pitch-preserving playback speed (`wsola`) from sample-rate
//! conversion and subtle clock-drift resampling (`rubato`).
//!
//! Both stages bypass cleanly at 0% overhead when inactive (`speed == 1.0` and
//! `input_rate == output_rate` with `drift_ratio == 1.0`).

use std::num::{NonZeroU16, NonZeroU32};

use media_core::{MediaError, PlaybackSpeed};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use wsola::TimeStretch;

/// Maximum relative drift correction applied to the asynchronous resampler (±2%).
pub const MAX_DRIFT_ADJUSTMENT: f64 = 0.02;
/// Fixed input chunk size (in frames) for `rubato::Async` processing.
const RESAMPLER_CHUNK_FRAMES: usize = 512;

/// Two-stage streaming DSP processor over interleaved `f32` audio samples.
///
/// 1. **Time-stretch (`wsola::TimeStretch`)**: changes tempo (`0.25x..=4.0x`) while preserving
///    vocal and musical pitch. Bypassed at `1.0x`.
/// 2. **Asynchronous sinc resampler (`rubato::Async`)**: handles sample-rate mismatch and smooth
///    clock-drift correction (`±2%`). Bypassed when `input_rate == output_rate` and drift is `1.0`.
pub struct AudioDspPipeline {
    input_rate: NonZeroU32,
    output_rate: NonZeroU32,
    channels_u16: NonZeroU16,
    channels: usize,
    speed: PlaybackSpeed,
    drift_ratio: f64,
    stretcher: Option<TimeStretch>,
    stretch_scratch: Vec<f32>,
    stretch_out: Vec<f32>,
    resampler: Option<Async<f32>>,
    resample_queue: Vec<f32>,
    resample_scratch: Vec<f32>,
}

impl AudioDspPipeline {
    /// Constructs a new DSP pipeline for `(input_rate -> output_rate, channels)`.
    ///
    /// Both the WSOLA time-stretcher and Rubato sinc filter bank are allocated lazily on first
    /// non-unity use so normal 1.0× playback at native rate incurs zero DSP heap footprint.
    pub fn new(input_rate: u32, output_rate: u32, channels: u16) -> Result<Self, MediaError> {
        let in_rate = NonZeroU32::new(input_rate).ok_or_else(|| MediaError::DecodeFailed {
            detail: "audio DSP input sample rate must be non-zero".into(),
        })?;
        let out_rate = NonZeroU32::new(output_rate).ok_or_else(|| MediaError::DecodeFailed {
            detail: "audio DSP output sample rate must be non-zero".into(),
        })?;
        let ch = NonZeroU16::new(channels).ok_or_else(|| MediaError::DecodeFailed {
            detail: "audio DSP channel count must be non-zero".into(),
        })?;

        Ok(Self {
            input_rate: in_rate,
            output_rate: out_rate,
            channels_u16: ch,
            channels: usize::from(ch.get()),
            speed: PlaybackSpeed::NORMAL,
            drift_ratio: 1.0,
            stretcher: None,
            stretch_scratch: Vec::new(),
            stretch_out: Vec::new(),
            resampler: None,
            resample_queue: Vec::new(),
            resample_scratch: Vec::new(),
        })
    }

    pub const fn input_rate(&self) -> u32 {
        self.input_rate.get()
    }

    pub const fn output_rate(&self) -> u32 {
        self.output_rate.get()
    }

    pub const fn channels(&self) -> usize {
        self.channels
    }

    pub const fn speed(&self) -> PlaybackSpeed {
        self.speed
    }

    pub const fn drift_ratio(&self) -> f64 {
        self.drift_ratio
    }

    /// Estimated media-time duration (in microseconds) currently buffered inside the DSP stages
    /// (WSOLA unconsumed lookahead + resampler input queue) not yet emitted to the output ring.
    pub fn buffered_input_duration_us(&self) -> i64 {
        let in_rate = f64::from(self.input_rate.get());
        let wsola_us = if !self.speed.is_normal()
            && let Some(stretcher) = self.stretcher.as_ref()
        {
            // `wsola::Config::default()` retains ~12 ms of look-behind search history behind the
            // synthesis cursor; only samples beyond that history represent un-emitted lookahead.
            let history_frames = ((in_rate * 0.012).round() as usize).max(1);
            let pending_frames = stretcher.buffered().saturating_sub(history_frames);
            ((pending_frames as f64 / in_rate) * 1_000_000.0).round() as i64
        } else {
            0
        };
        let resample_frames = self.resample_queue.len() / self.channels.max(1);
        let resample_us = if resample_frames > 0 {
            ((resample_frames as f64 / in_rate) * 1_000_000.0 * f64::from(self.speed.as_f32()))
                .round() as i64
        } else {
            0
        };
        wsola_us.saturating_add(resample_us)
    }

    #[cfg(test)]
    pub const fn has_stretcher(&self) -> bool {
        self.stretcher.is_some()
    }

    #[cfg(test)]
    pub const fn has_resampler(&self) -> bool {
        self.resampler.is_some()
    }

    fn ensure_stretcher(&mut self) -> Result<(), MediaError> {
        if self.stretcher.is_none() {
            let mut stretcher =
                TimeStretch::new(self.input_rate, self.channels_u16).map_err(|err| {
                    MediaError::DecodeFailed {
                        detail: format!("failed to initialize WSOLA time-stretcher: {err}"),
                    }
                })?;
            stretcher.set_tempo(self.speed.as_f32());
            let min_stretch = stretcher.min_output_buff_size();
            // Keep scratch an exact multiple of `min_output_buff_size()` as required by `wsola::pull`.
            self.stretch_scratch = vec![0.0f32; min_stretch.saturating_mul(4).max(min_stretch)];
            self.stretcher = Some(stretcher);
        }
        Ok(())
    }

    fn ensure_resampler(&mut self) -> Result<(), MediaError> {
        if self.resampler.is_none() {
            let base_ratio = f64::from(self.output_rate.get()) / f64::from(self.input_rate.get());
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: Some(0.95),
                interpolation: SincInterpolationType::Cubic,
                oversampling_factor: 128,
                window: WindowFunction::BlackmanHarris2,
            };
            let mut resampler = Async::<f32>::new_sinc(
                base_ratio,
                1.0 + MAX_DRIFT_ADJUSTMENT,
                &params,
                RESAMPLER_CHUNK_FRAMES,
                self.channels,
                FixedAsync::Input,
            )
            .map_err(|err| MediaError::DecodeFailed {
                detail: format!("failed to initialize rubato resampler: {err}"),
            })?;
            if (self.drift_ratio - 1.0).abs() >= 1e-7 {
                let _ = resampler.set_resample_ratio_relative(self.drift_ratio, true);
            }
            let max_out_frames = resampler.output_frames_max();
            self.resample_scratch = vec![0.0f32; max_out_frames.saturating_mul(self.channels)];
            self.resampler = Some(resampler);
        }
        Ok(())
    }

    /// Updates playback speed (pitch-preserving via WSOLA).
    pub fn set_speed(&mut self, speed: PlaybackSpeed) {
        if (speed.as_f32() - self.speed.as_f32()).abs() < 1e-5 {
            return;
        }
        let was_normal = self.speed.is_normal();
        self.speed = speed;
        if let Some(stretcher) = self.stretcher.as_mut() {
            stretcher.set_tempo(speed.as_f32());
            if speed.is_normal() && !was_normal {
                stretcher.reset();
            }
        }
    }

    /// Updates subtle asynchronous resampling drift ratio relative to `output_rate / input_rate`.
    ///
    /// Clamped to `[1.0 - MAX_DRIFT_ADJUSTMENT, 1.0 + MAX_DRIFT_ADJUSTMENT]` (±2%).
    pub fn set_drift_ratio(&mut self, relative_ratio: f64) {
        let clamped = if relative_ratio.is_finite() {
            relative_ratio.clamp(1.0 - MAX_DRIFT_ADJUSTMENT, 1.0 + MAX_DRIFT_ADJUSTMENT)
        } else {
            1.0
        };
        if (clamped - self.drift_ratio).abs() < 1e-7 {
            return;
        }
        self.drift_ratio = clamped;
        if let Some(resampler) = self.resampler.as_mut() {
            let _ = resampler.set_resample_ratio_relative(clamped, true);
        }
    }

    /// Resets all buffered DSP history without allocating unused stages.
    pub fn reset(&mut self) {
        if let Some(stretcher) = self.stretcher.as_mut() {
            stretcher.reset();
        }
        self.stretch_out.clear();
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        self.resample_queue.clear();
    }

    /// Processes interleaved `f32` input samples and appends output samples to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), MediaError> {
        if input.is_empty() {
            return Ok(());
        }
        if !input.len().is_multiple_of(self.channels) {
            return Err(MediaError::DecodeFailed {
                detail: format!(
                    "unaligned audio buffer ({} samples for {} channels)",
                    input.len(),
                    self.channels
                ),
            });
        }

        // Fast bypass when 1.0x speed, matching rates, and zero drift adjustment.
        if self.speed.is_normal() && self.is_resampler_bypassed() && self.resample_queue.is_empty()
        {
            out.extend_from_slice(input);
            return Ok(());
        }

        // Stage 1: Pitch-preserving WSOLA time-stretch (bypassed and unallocated at 1.0x).
        self.stretch_out.clear();
        let after_stretch: &[f32] = if self.speed.is_normal() {
            input
        } else {
            self.ensure_stretcher()?;
            let stretcher = self
                .stretcher
                .as_mut()
                .expect("stretcher initialized by ensure_stretcher");
            stretcher.push(input);
            loop {
                match stretcher.pull(&mut self.stretch_scratch) {
                    Ok(written) if written > 0 => {
                        self.stretch_out
                            .extend_from_slice(&self.stretch_scratch[..written]);
                    }
                    Ok(_) | Err(wsola::Error::NotEnoughInput) => break,
                    Err(err) => {
                        return Err(MediaError::DecodeFailed {
                            detail: format!("WSOLA stretch failed: {err}"),
                        });
                    }
                }
            }
            &self.stretch_out
        };

        if after_stretch.is_empty() {
            return Ok(());
        }

        // Stage 2: Sample-rate conversion + drift resampling (bypassed and unallocated when unity).
        if self.is_resampler_bypassed() && self.resample_queue.is_empty() {
            out.extend_from_slice(after_stretch);
            return Ok(());
        }

        self.resample_queue.extend_from_slice(after_stretch);
        self.pump_resampler(out)
    }

    /// Drains any buffered WSOLA / resampler tail samples at end-of-stream into `out`.
    pub fn drain(&mut self, out: &mut Vec<f32>) -> Result<(), MediaError> {
        if !self.speed.is_normal()
            && let Some(stretcher) = self.stretcher.as_mut()
        {
            stretcher.set_draining();
            self.stretch_out.clear();
            loop {
                match stretcher.pull(&mut self.stretch_scratch) {
                    Ok(written) if written > 0 => {
                        self.stretch_out
                            .extend_from_slice(&self.stretch_scratch[..written]);
                    }
                    Ok(_) | Err(wsola::Error::NotEnoughInput) => break,
                    Err(err) => {
                        return Err(MediaError::DecodeFailed {
                            detail: format!("WSOLA drain failed: {err}"),
                        });
                    }
                }
            }
            if !self.stretch_out.is_empty() {
                if self.is_resampler_bypassed() && self.resample_queue.is_empty() {
                    out.extend_from_slice(&self.stretch_out);
                } else {
                    self.resample_queue.extend_from_slice(&self.stretch_out);
                }
            }
        }

        if !self.resample_queue.is_empty() {
            self.pump_resampler(out)?;
            let rem_frames = self.resample_queue.len() / self.channels;
            if rem_frames > 0 {
                self.ensure_resampler()?;
                let resampler = self
                    .resampler
                    .as_mut()
                    .expect("resampler initialized by ensure_resampler");
                let needed_in = resampler.input_frames_next();
                let padded_samples = needed_in.saturating_mul(self.channels);
                self.resample_queue.resize(padded_samples, 0.0);
                let out_frames_max = resampler.output_frames_max();
                let out_samples_max = out_frames_max.saturating_mul(self.channels);
                if self.resample_scratch.len() < out_samples_max {
                    self.resample_scratch.resize(out_samples_max, 0.0);
                }
                let in_adapter = InterleavedSlice::new(
                    &self.resample_queue[..padded_samples],
                    self.channels,
                    needed_in,
                )
                .map_err(|err| MediaError::DecodeFailed {
                    detail: format!("resampler drain input adapter error: {err}"),
                })?;
                let mut out_adapter = InterleavedSlice::new_mut(
                    &mut self.resample_scratch[..out_samples_max],
                    self.channels,
                    out_frames_max,
                )
                .map_err(|err| MediaError::DecodeFailed {
                    detail: format!("resampler drain output adapter error: {err}"),
                })?;
                let indexing = rubato::Indexing::new().partial_len(rem_frames);
                let (_used, produced) = resampler
                    .process_into_buffer(&in_adapter, &mut out_adapter, Some(&indexing))
                    .map_err(|err| MediaError::DecodeFailed {
                        detail: format!("resampler drain failed: {err}"),
                    })?;
                let expected_out = ((rem_frames as f64) * resampler.resample_ratio())
                    .round()
                    .clamp(0.0, produced as f64) as usize;
                out.extend_from_slice(
                    &self.resample_scratch[..expected_out.saturating_mul(self.channels)],
                );
                self.resample_queue.clear();
            }
        }
        Ok(())
    }

    fn is_resampler_bypassed(&self) -> bool {
        self.input_rate == self.output_rate && (self.drift_ratio - 1.0).abs() < 1e-6
    }

    fn pump_resampler(&mut self, out: &mut Vec<f32>) -> Result<(), MediaError> {
        self.ensure_resampler()?;
        let resampler = self
            .resampler
            .as_mut()
            .expect("resampler initialized by ensure_resampler");
        let mut consumed_samples = 0usize;
        loop {
            let needed_frames = resampler.input_frames_next();
            let needed_samples = needed_frames.saturating_mul(self.channels);
            if self.resample_queue.len().saturating_sub(consumed_samples) < needed_samples {
                break;
            }
            let out_frames_max = resampler.output_frames_max();
            let out_samples_max = out_frames_max.saturating_mul(self.channels);
            if self.resample_scratch.len() < out_samples_max {
                self.resample_scratch.resize(out_samples_max, 0.0);
            }

            let in_slice =
                &self.resample_queue[consumed_samples..consumed_samples + needed_samples];
            let in_adapter = InterleavedSlice::new(in_slice, self.channels, needed_frames)
                .map_err(|err| MediaError::DecodeFailed {
                    detail: format!("resampler input adapter error: {err}"),
                })?;
            let mut out_adapter = InterleavedSlice::new_mut(
                &mut self.resample_scratch[..out_samples_max],
                self.channels,
                out_frames_max,
            )
            .map_err(|err| MediaError::DecodeFailed {
                detail: format!("resampler output adapter error: {err}"),
            })?;

            let (used_frames, produced_frames) = resampler
                .process_into_buffer(&in_adapter, &mut out_adapter, None)
                .map_err(|err| MediaError::DecodeFailed {
                    detail: format!("resampler process failed: {err}"),
                })?;
            consumed_samples += used_frames.saturating_mul(self.channels);
            out.extend_from_slice(
                &self.resample_scratch[..produced_frames.saturating_mul(self.channels)],
            );
        }
        if consumed_samples > 0 {
            self.resample_queue.drain(..consumed_samples);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;

    fn generate_stereo_sine(sample_rate: u32, freq_hz: f32, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (TAU * freq_hz * (i as f32) / (sample_rate as f32)).sin() * 0.5;
            out.push(s);
            out.push(s);
        }
        out
    }

    /// Estimates fundamental frequency of channel 0 using positive-going zero crossings in the
    /// steady middle half of an interleaved stereo signal.
    fn estimate_frequency_hz(interleaved: &[f32], sample_rate: u32) -> f32 {
        let frames = interleaved.len() / 2;
        let start = frames / 4;
        let end = (frames * 3) / 4;
        let mut crossings = 0u32;
        let mut prev = interleaved[start * 2];
        for frame in (start + 1)..end {
            let cur = interleaved[frame * 2];
            if prev <= 0.0 && cur > 0.0 {
                crossings += 1;
            }
            prev = cur;
        }
        let duration_secs = (end - start) as f32 / sample_rate as f32;
        crossings as f32 / duration_secs
    }

    #[test]
    fn unity_bypass_is_bit_exact() {
        let mut dsp = AudioDspPipeline::new(48_000, 48_000, 2).expect("init dsp");
        assert!(!dsp.has_stretcher());
        assert!(!dsp.has_resampler());
        let input = generate_stereo_sine(48_000, 440.0, 2_048);
        let mut out = Vec::new();
        dsp.process(&input, &mut out).expect("process");
        dsp.drain(&mut out).expect("drain");
        dsp.reset();
        assert_eq!(out, input);
        assert!(
            !dsp.has_stretcher() && !dsp.has_resampler(),
            "unity 1.0x playback must not allocate WSOLA or Rubato stages"
        );
    }

    #[test]
    fn stages_allocate_independently_only_when_used() {
        let mut dsp = AudioDspPipeline::new(48_000, 48_000, 2).expect("init dsp");
        let input = generate_stereo_sine(48_000, 440.0, 2_048);
        let mut out = Vec::new();

        dsp.set_speed(PlaybackSpeed::new(1.25));
        assert!(!dsp.has_stretcher(), "set_speed alone should stay lazy");
        dsp.process(&input, &mut out).expect("process 1.25x");
        assert!(dsp.has_stretcher());
        assert!(!dsp.has_resampler());

        dsp.set_drift_ratio(1.01);
        dsp.process(&input, &mut out).expect("process drift");
        assert!(dsp.has_resampler());
    }

    #[test]
    fn resampler_converts_44100_to_48000_and_clamps_drift_ratio() {
        let mut dsp = AudioDspPipeline::new(44_100, 48_000, 2).expect("init dsp");
        dsp.set_drift_ratio(1.5);
        assert!((dsp.drift_ratio() - (1.0 + MAX_DRIFT_ADJUSTMENT)).abs() < 1e-6);
        dsp.set_drift_ratio(f64::NAN);
        assert!((dsp.drift_ratio() - 1.0).abs() < 1e-6);

        let input = generate_stereo_sine(44_100, 440.0, 44_100);
        let mut out = Vec::new();
        dsp.process(&input, &mut out).expect("resample");
        dsp.drain(&mut out).expect("drain");

        let out_frames = out.len() / 2;
        assert!(
            (out_frames as i64 - 48_000).abs() < 1_000,
            "expected ~48000 frames, got {out_frames}"
        );
        let freq = estimate_frequency_hz(&out, 48_000);
        assert!(
            (freq - 440.0).abs() < 10.0,
            "expected ~440 Hz after resampling, got {freq} Hz"
        );
    }

    #[test]
    fn wsola_time_stretch_changes_duration_while_preserving_pitch() {
        let mut dsp = AudioDspPipeline::new(48_000, 48_000, 2).expect("init dsp");
        let input = generate_stereo_sine(48_000, 440.0, 48_000);

        // 1.5x faster -> ~32_000 frames (~0.667 s), pitch stays at 440 Hz (not 660 Hz).
        dsp.set_speed(PlaybackSpeed::new(1.5));
        let mut fast = Vec::new();
        dsp.process(&input, &mut fast).expect("process 1.5x");
        dsp.drain(&mut fast).expect("drain 1.5x");
        let fast_frames = fast.len() / 2;
        assert!(
            (fast_frames as i64 - 32_000).abs() < 3_500,
            "expected ~32000 frames at 1.5x, got {fast_frames}"
        );
        let fast_freq = estimate_frequency_hz(&fast, 48_000);
        assert!(
            (fast_freq - 440.0).abs() < 25.0,
            "1.5x pitch drifted unexpectedly: {fast_freq} Hz"
        );

        // 0.5x slower -> ~96_000 frames (~2.0 s), pitch stays at 440 Hz (not 220 Hz).
        dsp.reset();
        dsp.set_speed(PlaybackSpeed::new(0.5));
        let mut slow = Vec::new();
        dsp.process(&input, &mut slow).expect("process 0.5x");
        dsp.drain(&mut slow).expect("drain 0.5x");
        let slow_frames = slow.len() / 2;
        assert!(
            (slow_frames as i64 - 96_000).abs() < 5_000,
            "expected ~96000 frames at 0.5x, got {slow_frames}"
        );
        let slow_freq = estimate_frequency_hz(&slow, 48_000);
        assert!(
            (slow_freq - 440.0).abs() < 25.0,
            "0.5x pitch drifted unexpectedly: {slow_freq} Hz"
        );
    }
}
