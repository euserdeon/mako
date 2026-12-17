//! Event-driven Windows Core Audio master volume/mute watcher and low-latency adjuster.
//!
//! Uses `IAudioEndpointVolumeCallback` + `IMMNotificationClient` so volume changes (from hardware
//! knobs, headset wheels, apps, or our key hook) arrive instantaneously at `0.00%` idle CPU and
//! survive default output device switches (e.g. plugging in headphones).

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use shell_core::step_volume_percent;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{PCWSTR, Result as WinResult, implement};

use super::{WM_HUD_AUDIO_CHANGED, WM_HUD_AUDIO_REBIND};

const UNSET_PACKED: u16 = u16::MAX;

#[inline]
pub(crate) fn pack_volume_state(percent: u8, muted: bool) -> u16 {
    ((u16::from(muted)) << 8) | u16::from(percent.min(100))
}

#[cfg(test)]
#[inline]
fn unpack_volume_state(packed: u16) -> (u8, bool) {
    ((packed & 0xFF).min(100) as u8, (packed >> 8) != 0)
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeCallback {
    target_hwnd: isize,
    last_state: Arc<AtomicU16>,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeCallback_Impl {
    fn OnNotify(&self, pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> WinResult<()> {
        if pnotify.is_null() {
            return Ok(());
        }
        // SAFETY: Core Audio passes a valid pointer for the duration of `OnNotify`.
        let data = unsafe { &*pnotify };
        let pct = (data.fMasterVolume.clamp(0.0, 1.0) * 100.0).round() as u8;
        let muted = data.bMuted.as_bool();
        let packed = pack_volume_state(pct, muted);
        let prev = self.last_state.swap(packed, Ordering::AcqRel);
        if prev != packed && self.target_hwnd != 0 {
            let hwnd = HWND(self.target_hwnd as *mut c_void);
            // SAFETY: Thread-safe async notification to our HUD service window.
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    WM_HUD_AUDIO_CHANGED,
                    WPARAM(usize::from(pct)),
                    LPARAM(isize::from(muted)),
                )
            };
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceChangeClient {
    target_hwnd: isize,
}

impl IMMNotificationClient_Impl for DeviceChangeClient_Impl {
    fn OnDeviceStateChanged(&self, _pwstrdeviceid: &PCWSTR, _dwnewstate: DEVICE_STATE) -> WinResult<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> WinResult<()> {
        if flow == eRender && role == eConsole && self.target_hwnd != 0 {
            let hwnd = HWND(self.target_hwnd as *mut c_void);
            // SAFETY: Thread-safe async notification asking the HUD thread to rebind its endpoint.
            let _ = unsafe {
                PostMessageW(Some(hwnd), WM_HUD_AUDIO_REBIND, WPARAM(0), LPARAM(0))
            };
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> WinResult<()> {
        Ok(())
    }
}

/// Live Core Audio endpoint subscription held on the HUD service thread.
pub(crate) struct AudioWatcher {
    target_hwnd: isize,
    enumerator: IMMDeviceEnumerator,
    device_client: IMMNotificationClient,
    endpoint: Option<IAudioEndpointVolume>,
    volume_cb: Option<IAudioEndpointVolumeCallback>,
    last_state: Arc<AtomicU16>,
}

impl AudioWatcher {
    /// Connects to the default render audio endpoint and registers change callbacks.
    /// Requires COM to be initialized on the calling thread.
    pub(crate) fn install(target_hwnd: HWND) -> Option<Self> {
        let hwnd_raw = target_hwnd.0 as isize;
        // SAFETY: COM is initialized on the HUD thread before calling `install`.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
        let device_client: IMMNotificationClient = DeviceChangeClient {
            target_hwnd: hwnd_raw,
        }
        .into();
        // SAFETY: Unregistered cleanly in `Drop`.
        let _ = unsafe { enumerator.RegisterEndpointNotificationCallback(&device_client) };

        let mut watcher = Self {
            target_hwnd: hwnd_raw,
            enumerator,
            device_client,
            endpoint: None,
            volume_cb: None,
            last_state: Arc::new(AtomicU16::new(UNSET_PACKED)),
        };
        watcher.rebind();
        Some(watcher)
    }

    /// Re-attaches the volume callback to the current default console render device.
    pub(crate) fn rebind(&mut self) {
        self.unbind_endpoint();
        // SAFETY: Queries default render endpoint on this COM-initialized thread.
        let Ok(dev) = (unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }) else {
            return;
        };
        let Ok(ep_vol) = (unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }) else {
            return;
        };

        // Seed `last_state` with current OS state so startup/rebind never flashes a spurious HUD.
        let pct = unsafe { ep_vol.GetMasterVolumeLevelScalar() }
            .map(|s| (s.clamp(0.0, 1.0) * 100.0).round() as u8)
            .unwrap_or(50);
        let muted = unsafe { ep_vol.GetMute() }.is_ok_and(|m| m.as_bool());
        self.last_state
            .store(pack_volume_state(pct, muted), Ordering::Release);

        let cb: IAudioEndpointVolumeCallback = VolumeCallback {
            target_hwnd: self.target_hwnd,
            last_state: Arc::clone(&self.last_state),
        }
        .into();
        if unsafe { ep_vol.RegisterControlChangeNotify(&cb) }.is_ok() {
            self.endpoint = Some(ep_vol);
            self.volume_cb = Some(cb);
        }
    }

    /// What the sound comes out of, as Windows calls it.
    pub(crate) fn output_name(&self) -> Option<String> {
        let (_, _, devices) = crate::system_status::query_audio_state();
        devices.into_iter().find(|device| device.is_default).map(|device| device.name)
    }

    fn unbind_endpoint(&mut self) {
        if let (Some(ep), Some(cb)) = (self.endpoint.take(), self.volume_cb.take()) {
            // SAFETY: Balances `RegisterControlChangeNotify`.
            let _ = unsafe { ep.UnregisterControlChangeNotify(&cb) };
        }
    }

    /// Adjusts master volume by `delta_steps` (e.g. `+1` / `-1`), returning the resulting
    /// `(percent, muted)` pair to display immediately in the Liquid Glass HUD.
    pub(crate) fn adjust_volume(&mut self, delta_steps: i8) -> Option<(u8, bool)> {
        if self.endpoint.is_none() {
            self.rebind();
        }
        let ep = self.endpoint.as_ref()?;
        let cur_pct = unsafe { ep.GetMasterVolumeLevelScalar() }
            .ok()
            .map(|s| (s.clamp(0.0, 1.0) * 100.0).round() as u8)?;
        let cur_muted = unsafe { ep.GetMute() }.is_ok_and(|m| m.as_bool());

        let next_pct = step_volume_percent(cur_pct, delta_steps);
        let next_muted = if delta_steps > 0 && next_pct > 0 {
            false
        } else {
            cur_muted
        };
        let scalar = (f32::from(next_pct) / 100.0).clamp(0.0, 1.0);

        // Pre-record the target state so Core Audio's immediate echo callback does not duplicate it.
        self.last_state
            .store(pack_volume_state(next_pct, next_muted), Ordering::Release);
        // SAFETY: Valid COM endpoint interface with null event context GUID.
        let _ = unsafe { ep.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) };
        if cur_muted != next_muted {
            let _ = unsafe { ep.SetMute(next_muted, std::ptr::null()) };
        }
        Some((next_pct, next_muted))
    }

    /// Toggles master mute on the default render endpoint and returns `(percent, muted)`.
    pub(crate) fn toggle_mute(&mut self) -> Option<(u8, bool)> {
        if self.endpoint.is_none() {
            self.rebind();
        }
        let ep = self.endpoint.as_ref()?;
        let pct = unsafe { ep.GetMasterVolumeLevelScalar() }
            .ok()
            .map(|s| (s.clamp(0.0, 1.0) * 100.0).round() as u8)?;
        let cur_muted = unsafe { ep.GetMute() }.is_ok_and(|m| m.as_bool());
        let next_muted = !cur_muted;

        self.last_state
            .store(pack_volume_state(pct, next_muted), Ordering::Release);
        // SAFETY: Valid COM endpoint interface with null event context GUID.
        let _ = unsafe { ep.SetMute(next_muted, std::ptr::null()) };
        Some((pct, next_muted))
    }
}

impl Drop for AudioWatcher {
    fn drop(&mut self) {
        self.unbind_endpoint();
        // SAFETY: Balances `RegisterEndpointNotificationCallback`.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.device_client)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_state_packing_round_trips_and_clamps() {
        assert_eq!(unpack_volume_state(pack_volume_state(0, false)), (0, false));
        assert_eq!(unpack_volume_state(pack_volume_state(64, true)), (64, true));
        assert_eq!(
            unpack_volume_state(pack_volume_state(150, false)),
            (100, false)
        );
    }
}
