//! Shared Core Audio default render-endpoint change watcher (`IMMNotificationClient`).
//!
//! Used by both the system volume HUD (`hud::audio_watch`) and Mako Media's WASAPI output sink
//! so plugging in headphones or switching outputs rebinds cleanly with 0% idle CPU.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{PCWSTR, Result as WinResult, implement};

#[implement(IMMNotificationClient)]
struct DefaultRenderChangeClient {
    on_changed: Box<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for DefaultRenderChangeClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> WinResult<()> {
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
        if flow == eRender && role == eConsole {
            (self.on_changed)();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> WinResult<()> {
        Ok(())
    }
}

/// RAII subscription invoking a callback whenever Windows' default console render audio endpoint
/// changes. Unregisters cleanly on drop.
pub(crate) struct DefaultRenderDeviceWatch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DefaultRenderDeviceWatch {
    /// Registers a notification callback on an existing `IMMDeviceEnumerator`.
    pub(crate) fn register(
        enumerator: &IMMDeviceEnumerator,
        on_changed: impl Fn() + Send + Sync + 'static,
    ) -> WinResult<Self> {
        let client: IMMNotificationClient = DefaultRenderChangeClient {
            on_changed: Box::new(on_changed),
        }
        .into();
        // SAFETY: Registered on a live COM `IMMDeviceEnumerator`; balanced in `Drop`.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Self {
            enumerator: enumerator.clone(),
            client,
        })
    }

    /// Creates a new `MMDeviceEnumerator` (requires COM initialized on the calling thread) and
    /// registers `on_changed` for default console render-device switches.
    #[allow(dead_code)]
    pub(crate) fn new(on_changed: impl Fn() + Send + Sync + 'static) -> WinResult<Self> {
        // SAFETY: Caller has initialized COM on this thread.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        Self::register(&enumerator, on_changed)
    }
}

impl Drop for DefaultRenderDeviceWatch {
    fn drop(&mut self) {
        // SAFETY: Balances `RegisterEndpointNotificationCallback` in `register`.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}
