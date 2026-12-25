//! Event-driven WASAPI audio output sink with live default-device hot-swap.
//!
//! - Uses shared-mode `AUDCLNT_STREAMFLAGS_EVENTCALLBACK` so the render thread sleeps on Win32
//!   kernel events (`WaitForMultipleObjects`) instead of polling.
//! - While paused or idle, stops the `IAudioClient` and sleeps on `INFINITE` at **0% CPU**.
//! - Subscribes to [`crate::audio_device_watch::DefaultRenderDeviceWatch`] and handles
//!   `AUDCLNT_E_DEVICE_INVALIDATED` seamlessly when headphones or Bluetooth devices connect.
//! - Zero heap allocations and zero mutexes inside the active audio render loop.

use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use media_core::{AudioFormat, AudioSink, MediaError, PlaybackSpeed, Volume};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
    IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::audio_device_watch::DefaultRenderDeviceWatch;
use crate::media::audio_ring::{
    AudioClockShared, AudioRingConsumer, AudioRingProducer, DEFAULT_RING_CAPACITY_MS,
    audio_ring_channel,
};

/// `WAVE_FORMAT_IEEE_FLOAT` tag (32-bit IEEE float interleaved PCM).
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 0x0003;
/// Requested WASAPI shared-mode buffer duration in 100-nanosecond units (30 ms).
const WASAPI_BUFFER_DURATION_HNS: i64 = 300_000;
/// Timeout waiting on a WASAPI buffer event before checking device health (200 ms).
const WASAPI_EVENT_TIMEOUT_MS: u32 = 200;
/// How long to go without a device before looking for one again.
const NO_DEVICE_RETRY: Duration = Duration::from_millis(250);
/// How often sound that nobody hears is let go.
const NO_DEVICE_STEP_MS: u32 = 10;

/// RAII Win32 `HANDLE` wrapper for kernel event objects.
struct OwnedEvent(HANDLE);

// SAFETY: Win32 event handles are kernel objects safe to signal across threads via `SetEvent`.
unsafe impl Send for OwnedEvent {}
// SAFETY: Win32 event handles are thread-safe kernel objects.
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    fn new_auto_reset() -> Option<Self> {
        // SAFETY: Creates an unnamed auto-reset kernel event initially nonsignaled.
        unsafe { CreateEventW(None, false, false, None) }
            .ok()
            .filter(|h| !h.is_invalid())
            .map(Self)
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a valid live kernel event handle.
        let _ = unsafe { SetEvent(self.0) };
    }

    const fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle owned exclusively by `OwnedEvent`.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// RAII COM MTA initialization guard for the audio render thread.
struct ComMtaGuard(bool);

impl ComMtaGuard {
    fn init() -> Self {
        // SAFETY: Initializes COM multithreaded apartment on this worker thread.
        let ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self(ok)
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Control flags shared between [`WasapiAudioSink`] and its render thread.
struct RenderControl {
    paused: AtomicBool,
    rebind_requested: AtomicBool,
    shutdown: AtomicBool,
    control_event: OwnedEvent,
}

impl RenderControl {
    fn wake(&self) {
        self.control_event.signal();
    }
}

/// Active WASAPI endpoint handles and pre-allocated real-time render buffer.
struct ActiveEndpoint {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_event: OwnedEvent,
    buffer_frames: u32,
    stream_latency_us: i64,
    scratch: Vec<f32>,
    started: bool,
}

impl ActiveEndpoint {
    fn open(format: AudioFormat) -> windows::core::Result<Self> {
        // SAFETY: COM is initialized on the render thread.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        // SAFETY: Queries the current default console render device.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
        // SAFETY: Activates `IAudioClient` on the chosen render endpoint.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;

        let channels = format.channels.max(1);
        let sample_rate = format.sample_rate.max(1);
        let block_align = channels.saturating_mul(size_of::<f32>() as u16);
        let wave_fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT_TAG,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate.saturating_mul(u32::from(block_align)),
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: 0,
        };

        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // SAFETY: Initializes shared-mode event-driven WASAPI stream with OS format conversion.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                WASAPI_BUFFER_DURATION_HNS,
                0,
                &wave_fmt,
                None,
            )?;
        }

        let buffer_event = OwnedEvent::new_auto_reset()
            .ok_or_else(|| windows::core::Error::from_hresult(AUDCLNT_E_DEVICE_INVALIDATED))?;
        // SAFETY: Registers our auto-reset event for buffer-ready callbacks.
        unsafe { client.SetEventHandle(buffer_event.raw()) }?;

        // SAFETY: Queries exact allocated hardware/shared buffer size in frames.
        let buffer_frames = unsafe { client.GetBufferSize() }?;
        // SAFETY: Reads reported stream latency in 100-ns units; falls back to 0 if unavailable.
        let stream_latency_us = unsafe { client.GetStreamLatency() }
            .map(|hns| (hns / 10).max(0))
            .unwrap_or(0);
        // SAFETY: Obtains the render client interface for writing PCM frames.
        let render: IAudioRenderClient = unsafe { client.GetService() }?;

        let scratch = vec![0.0f32; (buffer_frames as usize).saturating_mul(usize::from(channels))];
        Ok(Self {
            client,
            render,
            buffer_event,
            buffer_frames,
            stream_latency_us,
            scratch,
            started: false,
        })
    }

    fn set_running(&mut self, running: bool) -> windows::core::Result<()> {
        if self.started == running {
            return Ok(());
        }
        if running {
            // SAFETY: Starts the initialized WASAPI stream.
            unsafe { self.client.Start() }?;
            self.started = true;
        } else {
            // SAFETY: Stops the running WASAPI stream so callbacks cease (0% idle CPU).
            unsafe { self.client.Stop() }?;
            self.started = false;
        }
        Ok(())
    }

    /// Fills all currently free frames in the WASAPI buffer from `consumer` without allocating.
    fn pump(
        &mut self,
        consumer: &mut AudioRingConsumer,
        format: AudioFormat,
    ) -> windows::core::Result<()> {
        // SAFETY: Queries frames currently queued in the WASAPI endpoint buffer.
        let padding = unsafe { self.client.GetCurrentPadding() }?;
        let available = self.buffer_frames.saturating_sub(padding);
        let rate = u64::from(format.sample_rate.max(1));
        let padding_us = ((u64::from(padding) * 1_000_000) / rate) as i64;
        consumer.set_device_latency_us(self.stream_latency_us.saturating_add(padding_us));

        if available == 0 {
            return Ok(());
        }

        let channels = usize::from(format.channels.max(1));
        let samples_needed = (available as usize).saturating_mul(channels);
        if samples_needed > self.scratch.len() {
            return Ok(());
        }

        let dst_slice = &mut self.scratch[..samples_needed];
        consumer.read_into_interleaved(dst_slice);

        // SAFETY: Acquires a writable WASAPI buffer for `available` float frames and releases it.
        unsafe {
            let raw_ptr = self.render.GetBuffer(available)?;
            let out_f32 = std::slice::from_raw_parts_mut(raw_ptr.cast::<f32>(), samples_needed);
            out_f32.copy_from_slice(dst_slice);
            self.render.ReleaseBuffer(available, 0)?;
        }
        Ok(())
    }
}

impl Drop for ActiveEndpoint {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: Stops the stream cleanly before COM release.
            let _ = unsafe { self.client.Stop() };
            self.started = false;
        }
    }
}

/// Real-time event-driven WASAPI implementation of [`media_core::AudioSink`].
pub struct WasapiAudioSink {
    format: Option<AudioFormat>,
    producer: Option<AudioRingProducer>,
    shared: Option<Arc<AudioClockShared>>,
    control: Option<Arc<RenderControl>>,
    thread: Option<JoinHandle<()>>,
    volume: Volume,
    muted: bool,
    speed: PlaybackSpeed,
    paused: bool,
}

impl Default for WasapiAudioSink {
    fn default() -> Self {
        Self::new()
    }
}

impl WasapiAudioSink {
    /// Creates an idle WASAPI sink with zero background threads until `configure` is called.
    pub fn new() -> Self {
        Self {
            format: None,
            producer: None,
            shared: None,
            control: None,
            thread: None,
            volume: Volume::FULL,
            muted: false,
            speed: PlaybackSpeed::NORMAL,
            paused: true,
        }
    }

    /// Takes ownership of the lock-free [`AudioRingProducer`] so the decode/DSP thread can push
    /// interleaved `f32` samples directly into the ring buffer.
    pub fn take_producer(&mut self) -> Option<AudioRingProducer> {
        self.producer.take()
    }

    /// Returns a mutable reference to the ring producer if still owned by this sink.
    pub fn producer_mut(&mut self) -> Option<&mut AudioRingProducer> {
        self.producer.as_mut()
    }

    /// Returns the lock-free shared clock handle for synchronizing [`media_core::MasterClock`].
    pub fn clock_shared(&self) -> Option<Arc<AudioClockShared>> {
        self.shared.clone()
    }

    /// Currently configured audio format, if any.
    pub const fn format(&self) -> Option<AudioFormat> {
        self.format
    }

    /// Stops and joins the render thread cleanly, releasing all WASAPI resources.
    pub fn shutdown(&mut self) {
        if let Some(ctrl) = self.control.take() {
            ctrl.shutdown.store(true, Ordering::Release);
            ctrl.wake();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.producer = None;
        self.shared = None;
        self.format = None;
        self.paused = true;
    }
}

impl AudioSink for WasapiAudioSink {
    fn configure(&mut self, format: AudioFormat) -> Result<(), MediaError> {
        if format.sample_rate == 0 || format.channels == 0 {
            return Err(MediaError::AudioDeviceUnavailable {
                detail: "invalid audio format (zero sample rate or channels)".into(),
            });
        }
        self.shutdown();

        let control_event =
            OwnedEvent::new_auto_reset().ok_or_else(|| MediaError::AudioDeviceUnavailable {
                detail: "failed to create WASAPI control event".into(),
            })?;
        let (producer, consumer, shared) = audio_ring_channel(format, DEFAULT_RING_CAPACITY_MS);
        shared.set_gain(self.volume, self.muted);
        shared.set_speed(self.speed);

        let control = Arc::new(RenderControl {
            paused: AtomicBool::new(true),
            rebind_requested: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            control_event,
        });

        let thread_ctrl = Arc::clone(&control);
        let handle = thread::Builder::new()
            .name("mako-wasapi-render".into())
            .spawn(move || render_thread_main(format, consumer, thread_ctrl))
            .map_err(|err| MediaError::AudioDeviceUnavailable {
                detail: format!("failed to spawn WASAPI render thread: {err}"),
            })?;

        self.format = Some(format);
        self.producer = Some(producer);
        self.shared = Some(shared);
        self.control = Some(control);
        self.thread = Some(handle);
        self.paused = true;
        Ok(())
    }

    fn set_gain(&mut self, volume: Volume, muted: bool) {
        self.volume = volume;
        self.muted = muted;
        if let Some(shared) = &self.shared {
            shared.set_gain(volume, muted);
        }
    }

    fn set_speed(&mut self, speed: PlaybackSpeed) {
        self.speed = speed;
        if let Some(shared) = &self.shared {
            shared.set_speed(speed);
        }
    }

    fn pause(&mut self) {
        self.paused = true;
        if let Some(ctrl) = &self.control {
            ctrl.paused.store(true, Ordering::Release);
            ctrl.wake();
        }
    }

    fn resume(&mut self) {
        self.paused = false;
        if let Some(ctrl) = &self.control {
            ctrl.paused.store(false, Ordering::Release);
            ctrl.wake();
        }
    }

    fn flush(&mut self) {
        if let Some(shared) = &self.shared {
            shared.request_flush();
        }
        if let Some(ctrl) = &self.control {
            ctrl.wake();
        }
    }

    fn buffered_duration_us(&self) -> i64 {
        self.shared.as_ref().map_or(0, |s| s.buffered_duration_us())
    }

    fn device_latency_us(&self) -> i64 {
        self.shared.as_ref().map_or(0, |s| s.device_latency_us())
    }
}

impl Drop for WasapiAudioSink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Lets the sound go at the pace it would play when there is no device for it. A film goes by its
/// sound: with the ring full for good it would stop at its first pictures, and never end.
fn play_to_nobody(
    control: &RenderControl,
    consumer: &mut AudioRingConsumer,
    format: AudioFormat,
) {
    consumer.set_device_latency_us(0);
    let rate = u128::from(format.sample_rate.max(1));
    let channels = usize::from(format.channels.max(1));
    let mut unheard: Vec<f32> = Vec::new();
    let mut gone = 0u128;
    let start = Instant::now();
    while start.elapsed() < NO_DEVICE_RETRY {
        // SAFETY: `control_event` is a valid live kernel event handle, and the wait is short.
        let _ = unsafe { WaitForSingleObject(control.control_event.raw(), NO_DEVICE_STEP_MS) };
        if control.shutdown.load(Ordering::Acquire)
            || control.paused.load(Ordering::Acquire)
            || control.rebind_requested.load(Ordering::Acquire)
        {
            return;
        }
        // Never more than one round's worth, even after the computer slept.
        let due = start.elapsed().min(NO_DEVICE_RETRY).as_micros() * rate / 1_000_000;
        unheard.resize((due - gone) as usize * channels, 0.0);
        consumer.read_into_interleaved(&mut unheard);
        gone = due;
    }
}

fn render_thread_main(
    format: AudioFormat,
    mut consumer: AudioRingConsumer,
    control: Arc<RenderControl>,
) {
    let _com = ComMtaGuard::init();

    // Register default-device change watcher so headphone/Bluetooth switches rebind seamlessly.
    let watch_ctrl = Arc::clone(&control);
    let _device_watch = DefaultRenderDeviceWatch::new(move || {
        watch_ctrl.rebind_requested.store(true, Ordering::Release);
        watch_ctrl.wake();
    })
    .ok();

    let mut endpoint: Option<ActiveEndpoint> = None;

    while !control.shutdown.load(Ordering::Acquire) {
        if control.paused.load(Ordering::Acquire) {
            if let Some(ep) = endpoint.as_mut() {
                let _ = ep.set_running(false);
            }
            // Sleep completely at 0% CPU until resumed, flushed, or shut down.
            // SAFETY: `control_event` is a valid live kernel event handle.
            let _ = unsafe { WaitForSingleObject(control.control_event.raw(), INFINITE) };
            continue;
        }

        if control.rebind_requested.swap(false, Ordering::AcqRel) {
            endpoint = None;
        }

        if endpoint.is_none() {
            let opened = ActiveEndpoint::open(format).and_then(|mut ep| {
                // Pre-fill initial buffer before starting to avoid startup clicks.
                let _ = ep.pump(&mut consumer, format);
                ep.set_running(true)?;
                Ok(ep)
            });
            match opened {
                Ok(ep) => endpoint = Some(ep),
                Err(_) => {
                    play_to_nobody(&control, &mut consumer, format);
                    continue;
                }
            }
        }

        let Some(ep) = endpoint.as_mut() else {
            continue;
        };
        if ep.set_running(true).is_err() {
            endpoint = None;
            continue;
        }

        let handles = [control.control_event.raw(), ep.buffer_event.raw()];
        // SAFETY: Both handles stay valid across the wait on this thread.
        let wait = unsafe { WaitForMultipleObjects(&handles, false, WASAPI_EVENT_TIMEOUT_MS) };

        if control.shutdown.load(Ordering::Acquire) {
            break;
        }
        if control.paused.load(Ordering::Acquire) {
            let _ = ep.set_running(false);
            continue;
        }
        if control.rebind_requested.swap(false, Ordering::AcqRel) {
            endpoint = None;
            continue;
        }

        // Pump whenever the buffer event fired (index 1) or on control wakeup (index 0).
        // Any endpoint failure (such as `AUDCLNT_E_DEVICE_INVALIDATED`) drops the stale client
        // so the next iteration re-opens the active default render device cleanly.
        if (wait == WAIT_OBJECT_0 || wait.0 == WAIT_OBJECT_0.0 + 1)
            && ep.pump(&mut consumer, format).is_err()
        {
            endpoint = None;
        }
    }

    drop(endpoint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_device_the_sound_goes_at_its_own_pace_and_a_pause_stops_it() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut producer, mut consumer, shared) = audio_ring_channel(format, 1_000);
        let second = vec![0.0; 48_000 * 2];
        let queued = producer.push_interleaved(&second, 1_000_000);
        let control = RenderControl {
            paused: AtomicBool::new(false),
            rebind_requested: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            control_event: OwnedEvent::new_auto_reset().expect("an event"),
        };
        let start = Instant::now();
        play_to_nobody(&control, &mut consumer, format);
        let gone = queued - shared.queued_frames();
        // About a quarter of a second of it, however late this thread was woken.
        assert!((9_600..=12_000).contains(&gone), "{gone} frames gone");
        assert!(start.elapsed() >= NO_DEVICE_RETRY);

        control.paused.store(true, Ordering::Release);
        let before = shared.queued_frames();
        play_to_nobody(&control, &mut consumer, format);
        assert_eq!(shared.queued_frames(), before);
    }

    #[test]
    fn wasapi_sink_rejects_invalid_format_and_shuts_down_cleanly_while_paused() {
        let mut sink = WasapiAudioSink::new();
        assert!(
            sink.configure(AudioFormat {
                sample_rate: 0,
                channels: 2,
            })
            .is_err()
        );
        assert!(
            sink.configure(AudioFormat {
                sample_rate: 48_000,
                channels: 0,
            })
            .is_err()
        );

        // Configures paused (zero audio played, worker sleeps on INFINITE event).
        sink.configure(AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        })
        .expect("configure paused WASAPI sink");
        assert_eq!(
            sink.format(),
            Some(AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            })
        );
        sink.set_gain(Volume::new(0.75), false);
        sink.set_speed(PlaybackSpeed::new(1.25));
        sink.flush();
        assert_eq!(sink.buffered_duration_us(), 0);
        assert!(sink.clock_shared().is_some());
        assert!(sink.take_producer().is_some());
        sink.shutdown();
        assert_eq!(sink.format(), None);
    }
}
