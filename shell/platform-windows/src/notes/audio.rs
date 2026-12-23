//! Local voice recording & playback for Mako Notes (Win32 `WaveIn` / `WaveOut`, PCM 16-bit WAV).
//!
//! Spawns a worker thread **only** while actively recording or playing and shuts it down cleanly
//! on Pause/Stop/Finish so idle cost is **0% GPU/CPU and zero background threads**.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notes_core::{AttachmentId, AudioMeta};
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEIN, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR,
    WHDR_DONE, waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset,
    waveInStart, waveInStop, waveInUnprepareHeader, waveOutClose, waveOutOpen, waveOutPrepareHeader,
    waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};

use super::attachments;

pub(super) const SAMPLE_RATE: u32 = 16_000;
pub(super) const WAVEFORM_BUCKETS: usize = 56;
pub(super) const PLAYBACK_SPEEDS: [f32; 4] = [1.0, 1.25, 1.5, 2.0];

/// Non-intrusive audio error variants mapped to localized UI notices (never `MessageBoxW`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudioError {
    NoMicrophone,
    Io,
}

/// Encodes mono 16-bit signed PCM samples into a standard 44-byte RIFF/WAVE file.
pub(super) fn encode_wav_pcm16(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() as u32).saturating_mul(2);
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format tag
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate.saturating_mul(2)).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Decodes a mono or stereo 16-bit PCM WAV buffer into `(sample_rate, mono_samples)`.
pub(super) fn decode_wav_pcm16(bytes: &[u8]) -> Option<(u32, Vec<i16>)> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut sample_rate = SAMPLE_RATE;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    let mut fmt_seen = false;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        pos += 8;
        let end = pos.checked_add(size)?.min(bytes.len());
        if id == b"fmt " && end - pos >= 16 {
            let tag = u16::from_le_bytes(bytes[pos..pos + 2].try_into().ok()?);
            if tag != 1 {
                return None; // Only uncompressed PCM supported.
            }
            channels = u16::from_le_bytes(bytes[pos + 2..pos + 4].try_into().ok()?).max(1);
            sample_rate = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?).max(1);
            bits_per_sample = u16::from_le_bytes(bytes[pos + 14..pos + 16].try_into().ok()?);
            fmt_seen = true;
        } else if id == b"data" {
            data_slice = Some(&bytes[pos..end]);
            break;
        }
        pos = end.saturating_add(size & 1);
    }
    if !fmt_seen || bits_per_sample != 16 {
        return None;
    }
    let data = data_slice?;
    let frame_bytes = (channels as usize) * 2;
    let frames = data.len() / frame_bytes;
    let mut out = Vec::with_capacity(frames);
    for f in 0..frames {
        let base = f * frame_bytes;
        let mut sum = 0i32;
        for c in 0..channels as usize {
            let idx = base + c * 2;
            sum += i32::from(i16::from_le_bytes([data[idx], data[idx + 1]]));
        }
        out.push((sum / i32::from(channels)) as i16);
    }
    Some((sample_rate, out))
}

/// Downsamples PCM samples into `buckets` normalized amplitude peaks (`0..=255`).
pub(super) fn compute_peaks(samples: &[i16], buckets: usize) -> Vec<u8> {
    if buckets == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![0; buckets];
    }
    let mut out = Vec::with_capacity(buckets);
    let len = samples.len();
    for i in 0..buckets {
        let start = i * len / buckets;
        let end = ((i + 1) * len / buckets).max(start + 1).min(len);
        let peak = samples[start..end]
            .iter()
            .map(|&s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        // Mild sqrt boost so quiet speech stays clearly legible in compact bars.
        let norm = (f32::from(peak) / 32_767.0).sqrt().clamp(0.0, 1.0);
        out.push((norm * 255.0 + 0.5) as u8);
    }
    out
}

/// Simple linear-interpolated resampling for `1× / 1.25× / 1.5× / 2×` playback speed.
pub(super) fn resample_speed(samples: &[i16], speed: f32) -> Vec<i16> {
    let sp = speed.clamp(0.5, 4.0);
    if (sp - 1.0).abs() < 0.01 || samples.len() < 2 {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as f32) / sp).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let max_idx = (samples.len() - 1) as f32;
    for i in 0..out_len {
        let pos = (i as f32 * sp).min(max_idx);
        let i0 = pos.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let frac = pos - i0 as f32;
        let v = f32::from(samples[i0]) * (1.0 - frac) + f32::from(samples[i1]) * frac;
        out.push(v.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16);
    }
    out
}

/// Formats milliseconds as `m:ss` (or `h:mm:ss` for long meetings).
pub(super) fn format_duration_ms(ms: u64) -> String {
    let secs = ms / 1000;
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = secs / 3600;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Active Win32 `WaveIn` microphone recording session.
pub(super) struct AudioRecorder {
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<i16>>>,
    started_at: Instant,
    worker: Option<JoinHandle<()>>,
}

impl AudioRecorder {
    /// Opens the default Windows capture device and begins recording mono 16 kHz PCM.
    pub(super) fn start() -> Result<Self, AudioError> {
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut hwi = HWAVEIN::default();
        // SAFETY: Probes availability of the default wave-in device; closed immediately if opened.
        let open_res = unsafe { waveInOpen(Some(&mut hwi), WAVE_MAPPER, &fmt, None, None, CALLBACK_NULL) };
        if open_res != 0 {
            return Err(AudioError::NoMicrophone);
        }
        // SAFETY: Valid handle returned by `waveInOpen`.
        unsafe {
            let _ = waveInClose(hwi);
        }

        let running = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let samples = Arc::new(Mutex::new(Vec::with_capacity(SAMPLE_RATE as usize * 10)));
        let r_flag = Arc::clone(&running);
        let p_flag = Arc::clone(&paused);
        let buf_arc = Arc::clone(&samples);

        let worker = thread::spawn(move || {
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut hwi = HWAVEIN::default();
            // SAFETY: Worker thread owns `hwi` exclusively and closes it before exiting.
            unsafe {
                if waveInOpen(Some(&mut hwi), WAVE_MAPPER, &fmt, None, None, CALLBACK_NULL) != 0 {
                    r_flag.store(false, Ordering::Release);
                    return;
                }
                const NUM_BUFS: usize = 3;
                const BUF_SAMPLES: usize = 1600; // 100 ms per buffer at 16 kHz
                let mut raw_bufs: Vec<Box<[i16]>> = (0..NUM_BUFS)
                    .map(|_| vec![0i16; BUF_SAMPLES].into_boxed_slice())
                    .collect();
                let mut hdrs: Vec<WAVEHDR> = raw_bufs
                    .iter_mut()
                    .map(|b| WAVEHDR {
                        lpData: windows::core::PSTR(b.as_mut_ptr().cast::<u8>()),
                        dwBufferLength: (BUF_SAMPLES * 2) as u32,
                        ..Default::default()
                    })
                    .collect();
                for hdr in &mut hdrs {
                    let _ = waveInPrepareHeader(hwi, hdr, std::mem::size_of::<WAVEHDR>() as u32);
                    let _ = waveInAddBuffer(hwi, hdr, std::mem::size_of::<WAVEHDR>() as u32);
                }
                let _ = waveInStart(hwi);
                while r_flag.load(Ordering::Acquire) {
                    for (hdr, raw) in hdrs.iter_mut().zip(raw_bufs.iter_mut()) {
                        if hdr.dwFlags & WHDR_DONE != 0 {
                            let n = (hdr.dwBytesRecorded as usize / 2).min(raw.len());
                            if n > 0 && !p_flag.load(Ordering::Acquire)
                                && let Ok(mut guard) = buf_arc.lock()
                            {
                                guard.extend_from_slice(&raw[..n]);
                            }
                            hdr.dwFlags &= !WHDR_DONE;
                            hdr.dwBytesRecorded = 0;
                            let _ = waveInAddBuffer(hwi, hdr, std::mem::size_of::<WAVEHDR>() as u32);
                        }
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                let _ = waveInStop(hwi);
                let _ = waveInReset(hwi);
                for hdr in &mut hdrs {
                    let _ = waveInUnprepareHeader(hwi, hdr, std::mem::size_of::<WAVEHDR>() as u32);
                }
                let _ = waveInClose(hwi);
            }
        });

        Ok(Self {
            running,
            paused,
            samples,
            started_at: Instant::now(),
            worker: Some(worker),
        })
    }

    pub(super) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub(super) fn toggle_pause(&self) {
        let next = !self.paused.load(Ordering::Acquire);
        self.paused.store(next, Ordering::Release);
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        self.samples
            .lock()
            .ok()
            .map_or(self.started_at.elapsed().as_millis() as u64, |g| {
                (g.len() as u64 * 1000) / u64::from(SAMPLE_RATE)
            })
    }

    pub(super) fn live_peaks(&self) -> Vec<u8> {
        self.samples
            .lock()
            .ok()
            .map_or_else(|| vec![0; 24], |g| {
                let tail_start = g.len().saturating_sub(SAMPLE_RATE as usize * 4);
                compute_peaks(&g[tail_start..], 24)
            })
    }

    /// Stops capture, encodes WAV bytes into `attachments_dir`, and returns [`AudioMeta`].
    pub(super) fn stop_and_save(
        mut self,
        dir: &Path,
        att_id: AttachmentId,
        title: String,
    ) -> Result<AudioMeta, AudioError> {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        let captured = self
            .samples
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let duration_ms = (captured.len() as u64 * 1000) / u64::from(SAMPLE_RATE);
        let peaks = compute_peaks(&captured, WAVEFORM_BUCKETS);
        let wav = encode_wav_pcm16(&captured, SAMPLE_RATE);
        let safe_name = format!("{title}.wav");
        let att = attachments::ingest_bytes(dir, &safe_name, "wav", &wav, att_id)
            .map_err(|_| AudioError::Io)?;
        Ok(AudioMeta {
            attachment_id: att.id,
            file_name: att.file_name,
            title,
            duration_ms,
            peaks,
        })
    }
}

impl Drop for AudioRecorder {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Active Win32 `WaveOut` playback session for one audio block.
pub(super) struct AudioPlayer {
    pub block_id: u64,
    running: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    played_frames: Arc<AtomicUsize>,
    start_offset_frames: usize,
    total_frames: usize,
    sample_rate: u32,
    worker: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    /// Starts playback of `file_name` inside `dir` starting at `seek_frac` (`0.0..=1.0`).
    pub(super) fn play(
        dir: &Path,
        block_id: u64,
        file_name: &str,
        seek_frac: f32,
        speed: f32,
    ) -> Result<Self, AudioError> {
        let path = dir.join(file_name);
        let bytes = std::fs::read(path).map_err(|_| AudioError::Io)?;
        let (sr, mono) = decode_wav_pcm16(&bytes).ok_or(AudioError::Io)?;
        let total_frames = mono.len().max(1);
        let start_offset_frames =
            ((seek_frac.clamp(0.0, 0.99) * mono.len() as f32).round() as usize).min(mono.len());
        let sliced = resample_speed(&mono[start_offset_frames..], speed);
        let running = Arc::new(AtomicBool::new(true));
        let done = Arc::new(AtomicBool::new(false));
        let played_frames = Arc::new(AtomicUsize::new(0));
        let r_flag = Arc::clone(&running);
        let d_flag = Arc::clone(&done);
        let p_cnt = Arc::clone(&played_frames);

        let worker = thread::spawn(move || {
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: sr,
                nAvgBytesPerSec: sr.saturating_mul(2),
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut hwo = HWAVEOUT::default();
            // SAFETY: Worker thread owns `hwo` and unprepares/closes it before returning.
            unsafe {
                if waveOutOpen(Some(&mut hwo), WAVE_MAPPER, &fmt, None, None, CALLBACK_NULL) != 0 {
                    d_flag.store(true, Ordering::Release);
                    return;
                }
                let mut pcm = sliced.into_boxed_slice();
                let mut hdr = WAVEHDR {
                    lpData: windows::core::PSTR(pcm.as_mut_ptr().cast::<u8>()),
                    dwBufferLength: (pcm.len().saturating_mul(2)) as u32,
                    ..Default::default()
                };
                let _ = waveOutPrepareHeader(hwo, &mut hdr, std::mem::size_of::<WAVEHDR>() as u32);
                let _ = waveOutWrite(hwo, &mut hdr, std::mem::size_of::<WAVEHDR>() as u32);
                let started = Instant::now();
                while r_flag.load(Ordering::Acquire) && (hdr.dwFlags & WHDR_DONE == 0) {
                    let est = (started.elapsed().as_secs_f32() * sr as f32 * speed) as usize;
                    p_cnt.store(est, Ordering::Release);
                    thread::sleep(Duration::from_millis(30));
                }
                let _ = waveOutReset(hwo);
                let _ = waveOutUnprepareHeader(hwo, &mut hdr, std::mem::size_of::<WAVEHDR>() as u32);
                let _ = waveOutClose(hwo);
            }
            d_flag.store(true, Ordering::Release);
        });

        Ok(Self {
            block_id,
            running,
            done,
            played_frames,
            start_offset_frames,
            total_frames,
            sample_rate: sr,
            worker: Some(worker),
        })
    }

    pub(super) fn is_finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub(super) fn progress(&self) -> f32 {
        let cur = self.start_offset_frames + self.played_frames.load(Ordering::Acquire);
        (cur as f32 / self.total_frames as f32).clamp(0.0, 1.0)
    }

    pub(super) fn current_ms(&self) -> u64 {
        let cur = (self.start_offset_frames + self.played_frames.load(Ordering::Acquire))
            .min(self.total_frames);
        (cur as u64 * 1000) / u64::from(self.sample_rate.max(1))
    }

    pub(super) fn stop(mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip_peaks_and_speed_resample() {
        let src: Vec<i16> = (0..1600)
            .map(|i| (((i as f32 * 0.08).sin()) * 20_000.0) as i16)
            .collect();
        let wav = encode_wav_pcm16(&src, SAMPLE_RATE);
        let (sr, back) = decode_wav_pcm16(&wav).expect("valid wav");
        assert_eq!(sr, SAMPLE_RATE);
        assert_eq!(back, src);

        let peaks = compute_peaks(&src, 32);
        assert_eq!(peaks.len(), 32);
        assert!(peaks.iter().all(|&p| p > 80));

        let fast = resample_speed(&src, 2.0);
        assert!((fast.len() as i32 - 800).abs() <= 2);

        assert_eq!(format_duration_ms(0), "0:00");
        assert_eq!(format_duration_ms(84_000), "1:24");
        assert_eq!(format_duration_ms(3_725_000), "1:02:05");

        // Malformed buffers fail gracefully without panicking.
        assert!(decode_wav_pcm16(b"not a wav").is_none());
    }
}
