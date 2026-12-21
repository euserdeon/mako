//! What Control Center shows of the devices around the PC, and acts on:
//! - paired Bluetooth devices, with their live connection (WinRT `DeviceInformation`), and
//!   connecting or disconnecting the ones that play sound (the Bluetooth audio driver's
//!   one-shot reconnect and disconnect, through `IKsControl`)
//! - the default audio output (`IPolicyConfig`, as the Windows sound settings set it)
//! - Nearby sharing (the `CDP` settings of the user)
//! - Windows' Cast and Task View panels (their shortcuts)

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use shell_core::{BluetoothDevice, BluetoothKind, NearbySharing};
use windows::Devices::Bluetooth::{BluetoothDevice as WinBluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationCollection, DeviceInformationKind,
};
use windows::Foundation::Collections::{IIterable, IMapView};
use windows::Foundation::{AsyncStatus, IAsyncOperation, IPropertyValue};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATEMASK_ALL, ERole, IDeviceTopology, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, eAll, eCommunications, eConsole, eMultimedia,
};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_ONESHOT_DISCONNECT,
    KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToGUID};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_K, VK_TAB};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, RuntimeType, w};

use super::{query_bluetooth_state, send_key_combo, take_com_string};
use crate::tracker::{ComStaGuard, to_wide_null};

// ---------------------------------------------------------------------------
// Bluetooth devices
// ---------------------------------------------------------------------------

/// The longest the paired devices are waited for. What has not come by then is left out.
const BLUETOOTH_QUERY_BUDGET: Duration = Duration::from_millis(1500);

/// How often a pending WinRT query is looked at while it is waited for.
const ASYNC_POLL: Duration = Duration::from_millis(10);

const AEP_IS_CONNECTED: &str = "System.Devices.Aep.IsConnected";
const AEP_CONTAINER_ID: &str = "System.Devices.Aep.ContainerId";
const AEP_COD_MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const AEP_COD_MINOR: &str = "System.Devices.Aep.Bluetooth.Cod.Minor";
const AEP_LE_APPEARANCE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";

/// `PKEY_Device_ContainerId`: `{8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c}`, pid 2. Every function
/// of one physical device (its Bluetooth link, its sound endpoints) shares this id.
const PKEY_DEVICE_CONTAINER_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x8c7e_d206_3f8a_4827_b3ab_ae9e_1fae_fc6c),
    pid: 2,
};

/// Paired devices whose sound endpoints the Bluetooth audio driver can connect and disconnect,
/// by Windows id, with their container. Filled by [`query_bluetooth_devices`].
static AUDIO_LINKED: Mutex<Vec<(String, GUID)>> = Mutex::new(Vec::new());

/// The device kind a classic Bluetooth class of device (the 24-bit `CoD`) stands for.
pub(crate) fn kind_from_class_of_device(cod: u32) -> BluetoothKind {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        0x01 => BluetoothKind::Computer,
        0x02 => BluetoothKind::Phone,
        // Audio/Video: wearable headset, hands-free, headphones; loudspeaker, portable audio,
        // car audio, hi-fi; gaming toy.
        0x04 => match minor {
            0x01 | 0x02 | 0x06 => BluetoothKind::Headphones,
            0x05 | 0x07 | 0x08 | 0x0A => BluetoothKind::Speaker,
            0x12 => BluetoothKind::Gamepad,
            _ => BluetoothKind::Other,
        },
        // Peripheral: the upper two minor bits say keyboard and/or pointer; the lower four,
        // joystick or gamepad among others.
        0x05 => match (minor >> 4) & 0x03 {
            0x01 | 0x03 => BluetoothKind::Keyboard,
            0x02 => BluetoothKind::Mouse,
            _ => match minor & 0x0F {
                0x01 | 0x02 => BluetoothKind::Gamepad,
                _ => BluetoothKind::Other,
            },
        },
        // Toy: game.
        0x08 if minor == 0x05 => BluetoothKind::Gamepad,
        _ => BluetoothKind::Other,
    }
}

/// The device kind a Bluetooth Low Energy appearance (category in the upper ten bits,
/// subcategory in the lower six) stands for.
pub(crate) fn kind_from_appearance(appearance: u16) -> BluetoothKind {
    let category = appearance >> 6;
    let subcategory = appearance & 0x3F;
    match category {
        0x001 => BluetoothKind::Phone,
        0x002 => BluetoothKind::Computer,
        // Human interface device: keyboard; mouse, touchpad; joystick, gamepad.
        0x00F => match subcategory {
            0x01 => BluetoothKind::Keyboard,
            0x02 | 0x09 => BluetoothKind::Mouse,
            0x03 | 0x04 => BluetoothKind::Gamepad,
            _ => BluetoothKind::Other,
        },
        // Audio sink (speakers, soundbars).
        0x021 => BluetoothKind::Speaker,
        // Wearable audio (earbuds, headsets, headphones) and hearing aids.
        0x025 | 0x029 => BluetoothKind::Headphones,
        // Gaming.
        0x02A => BluetoothKind::Gamepad,
        _ => BluetoothKind::Other,
    }
}

/// Connected devices first, then by name (case folded), then by id so the order is stable.
pub(crate) fn sort_bluetooth_devices(devices: &mut [BluetoothDevice]) {
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The remote address in an association endpoint id
/// (`Bluetooth#Bluetooth<radio>-<device>`), lower case; `None` when the id has none.
pub(crate) fn bluetooth_address(id: &str) -> Option<String> {
    let (_, address) = id.rsplit_once('-')?;
    let valid = address.len() == 17
        && address
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()));
    valid.then(|| address.to_ascii_lowercase())
}

/// One paired device as the query found it, before the classic and Low Energy halves of a
/// dual-mode device are joined.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FoundDevice {
    pub device: BluetoothDevice,
    pub container: Option<GUID>,
    pub classic: bool,
}

/// Joins the classic and Low Energy entries of one device (same container, else same address).
/// The classic entry is kept, as only it can be connected; the device counts as connected when
/// either half is, and takes the Low Energy kind when the classic class says nothing.
pub(crate) fn merge_found_devices(found: Vec<FoundDevice>) -> Vec<FoundDevice> {
    let mut merged: Vec<FoundDevice> = Vec::with_capacity(found.len());
    let mut ordered = found;
    // Classic entries first, so they are the ones kept.
    ordered.sort_by_key(|entry| !entry.classic);
    for entry in ordered {
        let address = bluetooth_address(&entry.device.id);
        let same = merged.iter_mut().find(|kept| {
            let same_container = entry.container.is_some() && kept.container == entry.container;
            let same_address = address.is_some() && bluetooth_address(&kept.device.id) == address;
            same_container || same_address
        });
        match same {
            Some(kept) => {
                kept.device.connected |= entry.device.connected;
                if kept.device.kind == BluetoothKind::Other {
                    kept.device.kind = entry.device.kind;
                }
                if kept.device.name.is_empty() {
                    kept.device.name = entry.device.name;
                }
                if kept.container.is_none() {
                    kept.container = entry.container;
                }
            }
            None => merged.push(entry),
        }
    }
    merged
}

/// The result of `op` once it completes, waiting no later than `deadline`. A query still
/// running then is cancelled.
fn result_by<T: RuntimeType + 'static>(op: &IAsyncOperation<T>, deadline: Instant) -> Option<T> {
    loop {
        match op.Status().ok()? {
            AsyncStatus::Completed => return op.GetResults().ok(),
            AsyncStatus::Started => {}
            _ => return None,
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = op.Cancel();
            return None;
        }
        std::thread::sleep(ASYNC_POLL.min(deadline - now));
    }
}

fn property_value(
    props: &IMapView<HSTRING, windows::core::IInspectable>,
    key: &str,
) -> Option<IPropertyValue> {
    props
        .Lookup(&HSTRING::from(key))
        .ok()
        .and_then(|value| value.cast::<IPropertyValue>().ok())
}

/// A whole number property, whichever unsigned width Windows stored it in.
fn unsigned_value(value: &IPropertyValue) -> Option<u32> {
    value
        .GetUInt32()
        .ok()
        .or_else(|| value.GetUInt16().ok().map(u32::from))
        .or_else(|| value.GetUInt8().ok().map(u32::from))
}

/// A paired device as the association endpoint query describes it.
fn found_device(info: &DeviceInformation, classic: bool) -> Option<FoundDevice> {
    let id = info.Id().ok()?.to_string_lossy();
    let name = info.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let name = name.trim().to_string();
    if id.is_empty() || name.is_empty() {
        return None;
    }
    let props = info.Properties().ok();
    let get = |key: &str| props.as_ref().and_then(|props| property_value(props, key));
    let connected = get(AEP_IS_CONNECTED)
        .and_then(|v| v.GetBoolean().ok())
        .unwrap_or(false);
    let container = get(AEP_CONTAINER_ID).and_then(|v| v.GetGuid().ok());
    let kind = if classic {
        let major = get(AEP_COD_MAJOR)
            .and_then(|v| unsigned_value(&v))
            .unwrap_or(0);
        let minor = get(AEP_COD_MINOR)
            .and_then(|v| unsigned_value(&v))
            .unwrap_or(0);
        kind_from_class_of_device(((major & 0x1F) << 8) | ((minor & 0x3F) << 2))
    } else {
        get(AEP_LE_APPEARANCE)
            .and_then(|v| unsigned_value(&v))
            .map(|appearance| kind_from_appearance(appearance as u16))
            .unwrap_or_default()
    };
    Some(FoundDevice {
        device: BluetoothDevice {
            id,
            name,
            connected,
            kind,
        },
        container,
        classic,
    })
}

/// Starts the query for the paired association endpoints of one Bluetooth flavour.
fn start_paired_query(
    selector: windows::core::Result<HSTRING>,
) -> Option<IAsyncOperation<DeviceInformationCollection>> {
    let properties: IIterable<HSTRING> = vec![
        HSTRING::from(AEP_IS_CONNECTED),
        HSTRING::from(AEP_CONTAINER_ID),
        HSTRING::from(AEP_COD_MAJOR),
        HSTRING::from(AEP_COD_MINOR),
        HSTRING::from(AEP_LE_APPEARANCE),
    ]
    .into();
    DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &selector.ok()?,
        &properties,
        DeviceInformationKind::AssociationEndpoint,
    )
    .ok()
}

/// The paired Bluetooth devices (classic and Low Energy) with their live connection and kind,
/// connected ones first, then by name. Waits at most [`BLUETOOTH_QUERY_BUDGET`] (both queries
/// run at once) and returns what came by then. Blocks: call it off the UI thread.
pub fn query_bluetooth_devices() -> Vec<BluetoothDevice> {
    let deadline = Instant::now() + BLUETOOTH_QUERY_BUDGET;
    let classic = start_paired_query(WinBluetoothDevice::GetDeviceSelectorFromPairingState(true));
    let low_energy = start_paired_query(BluetoothLEDevice::GetDeviceSelectorFromPairingState(true));
    let mut found = Vec::new();
    for (op, is_classic) in [(classic, true), (low_energy, false)] {
        let Some(collection) = op.and_then(|op| result_by(&op, deadline)) else {
            continue;
        };
        found.extend(
            collection
                .into_iter()
                .filter_map(|info| found_device(&info, is_classic)),
        );
    }
    let mut found = merge_found_devices(found);
    name_unknown_classic_devices(&mut found, deadline);
    remember_audio_linked(&found);
    let mut devices: Vec<BluetoothDevice> = found.into_iter().map(|entry| entry.device).collect();
    sort_bluetooth_devices(&mut devices);
    devices
}

/// Reads the whole class of device of the classic devices whose kind the association endpoint
/// properties left unknown (their minor class may lack the keyboard and pointer bits), by
/// `deadline`. All are asked at once.
fn name_unknown_classic_devices(found: &mut [FoundDevice], deadline: Instant) {
    let pending: Vec<(usize, IAsyncOperation<WinBluetoothDevice>)> = found
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.classic && entry.device.kind == BluetoothKind::Other)
        .filter_map(|(index, entry)| {
            let op = WinBluetoothDevice::FromIdAsync(&HSTRING::from(entry.device.id.as_str()));
            op.ok().map(|op| (index, op))
        })
        .collect();
    for (index, op) in pending {
        let Some(device) = result_by(&op, deadline) else {
            continue;
        };
        if let Ok(cod) = device.ClassOfDevice().and_then(|class| class.RawValue()) {
            found[index].device.kind = kind_from_class_of_device(cod);
        }
        let _ = device.Close();
    }
}

/// Notes which of `found` the Bluetooth audio driver can connect, for
/// [`set_bluetooth_device_connected`].
fn remember_audio_linked(found: &[FoundDevice]) {
    let wanted: Vec<GUID> = found
        .iter()
        .filter(|entry| entry.classic)
        .filter_map(|entry| entry.container)
        .collect();
    let reachable = if wanted.is_empty() {
        Vec::new()
    } else {
        let _com = ComStaGuard::init();
        bluetooth_audio_filters(&wanted)
            .into_iter()
            .map(|(container, _)| container)
            .collect::<Vec<_>>()
    };
    let linked = found
        .iter()
        .filter(|entry| entry.classic)
        .filter_map(|entry| {
            let container = entry.container?;
            reachable
                .contains(&container)
                .then(|| (entry.device.id.clone(), container))
        })
        .collect();
    *AUDIO_LINKED.lock().unwrap_or_else(PoisonError::into_inner) = linked;
}

/// The container id an audio endpoint belongs to.
fn endpoint_container(device: &IMMDevice) -> Option<GUID> {
    // SAFETY: Reads one property of a live endpoint; the PROPVARIANT is cleared after use.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store.GetValue(&PKEY_DEVICE_CONTAINER_ID).ok()?;
        let guid = PropVariantToGUID(&value).ok();
        let _ = PropVariantClear(&mut value);
        guid
    }
}

/// The kernel streaming filter an audio endpoint is wired to, as a device id the enumerator
/// opens.
fn endpoint_filter_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: Standard Core Audio topology walk from an endpoint to its adapter's filter.
    unsafe {
        let topology = device.Activate::<IDeviceTopology>(CLSCTX_ALL, None).ok()?;
        let connector = topology.GetConnector(0).ok()?;
        let id = connector
            .GetDeviceIdConnectedTo()
            .ok()
            .map(take_com_string)?;
        (!id.is_empty()).then_some(id)
    }
}

/// The Bluetooth audio filters (`IKsControl`) of the sound endpoints in the containers
/// `wanted`, one per filter, with the container each belongs to. Needs COM on this thread.
fn bluetooth_audio_filters(wanted: &[GUID]) -> Vec<(GUID, IKsControl)> {
    // SAFETY: Standard `MMDeviceEnumerator` activation and enumeration.
    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return Vec::new();
    };
    // SAFETY: As above; every endpoint, whatever its state, as a disconnected headset's are
    // unplugged.
    let Ok(endpoints) =
        (unsafe { enumerator.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL)) })
    else {
        return Vec::new();
    };
    let count = unsafe { endpoints.GetCount() }.unwrap_or(0);
    let mut seen_filters: Vec<String> = Vec::new();
    let mut filters = Vec::new();
    for index in 0..count {
        // SAFETY: `index` is below the collection's count.
        let Ok(endpoint) = (unsafe { endpoints.Item(index) }) else {
            continue;
        };
        let Some(container) = endpoint_container(&endpoint).filter(|c| wanted.contains(c)) else {
            continue;
        };
        let Some(filter_id) = endpoint_filter_id(&endpoint) else {
            continue;
        };
        if seen_filters.contains(&filter_id) {
            continue;
        }
        let wide = to_wide_null(&filter_id);
        // SAFETY: Opens the filter's device by the id Core Audio gave, as `IKsControl`.
        let control = unsafe {
            enumerator
                .GetDevice(PCWSTR(wide.as_ptr()))
                .and_then(|filter| filter.Activate::<IKsControl>(CLSCTX_ALL, None))
        };
        if let Ok(control) = control {
            seen_filters.push(filter_id);
            filters.push((container, control));
        }
    }
    filters
}

/// Asks the Bluetooth audio driver behind `control` to connect or drop its device: the
/// one-shot reconnect and disconnect properties (`KSPROPSETID_BtAudio`).
fn send_one_shot(control: &IKsControl, connect: bool) -> bool {
    let id = if connect {
        KSPROPERTY_ONESHOT_RECONNECT
    } else {
        KSPROPERTY_ONESHOT_DISCONNECT
    };
    let property = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: id.0 as u32,
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    let mut returned = 0u32;
    // SAFETY: A property request with no data, as the driver's one-shot properties take.
    unsafe {
        control
            .KsProperty(
                &property,
                std::mem::size_of::<KSIDENTIFIER>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
            )
            .is_ok()
    }
}

/// Connects or disconnects the paired device `id` (a [`BluetoothDevice::id`]).
///
/// Works for devices that play sound (headphones, speakers, headsets): Windows' Bluetooth
/// audio driver reconnects or drops them on request, through the documented kernel streaming
/// property set `KSPROPSETID_BtAudio`, as the sound settings and tools such as ToothTray do.
/// Nothing is injected anywhere. Windows offers no such request for keyboards, mice and other
/// devices: for them, and for a device the last [`query_bluetooth_devices`] did not find
/// reachable, this returns `false` and does nothing, and the caller opens the Bluetooth
/// settings. When it returns `true` the request runs on its own thread; the caller is never
/// held, and the change shows in the next query.
pub fn set_bluetooth_device_connected(id: &str, connect: bool) -> bool {
    let container = AUDIO_LINKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(known, _)| known == id)
        .map(|(_, container)| *container);
    let Some(container) = container else {
        return false;
    };
    std::thread::Builder::new()
        .name("mako-bt-connect".into())
        .spawn(move || {
            let _com = ComStaGuard::init();
            for (_, control) in bluetooth_audio_filters(&[container]) {
                let _ = send_one_shot(&control, connect);
            }
        })
        .is_ok()
}

// ---------------------------------------------------------------------------
// Default audio output
// ---------------------------------------------------------------------------

/// `CPolicyConfigClient`, the object the Windows sound settings use to set the default
/// endpoint.
pub(crate) const CLSID_POLICY_CONFIG_CLIENT: GUID =
    GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9);

/// `IPolicyConfig` (Windows 7 and later).
pub(crate) const IID_POLICY_CONFIG: GUID =
    GUID::from_u128(0xf867_9f50_850a_41cf_9c72_430f_2902_90c8);

/// The `IPolicyConfig` vtable up to `SetDefaultEndpoint`. Before it, after `IUnknown`'s three,
/// come ten methods not called here, in this order: `GetMixFormat`, `GetDeviceFormat`,
/// `ResetDeviceFormat`, `SetDeviceFormat`, `GetProcessingPeriod`, `SetProcessingPeriod`,
/// `GetShareMode`, `SetShareMode`, `GetPropertyValue`, `SetPropertyValue`.
#[repr(C)]
pub(crate) struct PolicyConfigVtbl {
    pub unknown: [*const c_void; 3],
    pub not_called: [*const c_void; 10],
    pub set_default_endpoint:
        unsafe extern "system" fn(this: *mut c_void, device_id: PCWSTR, role: ERole) -> HRESULT,
}

/// Makes the endpoint `id` (an [`shell_core::AudioDevice::id`], the Core Audio endpoint id)
/// the default output for every role (console, multimedia, communications), as the Windows
/// sound settings do. The change is made on its own thread; returns whether it was started.
pub fn set_default_audio_output(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let id = id.to_owned();
    std::thread::Builder::new()
        .name("mako-audio-default".into())
        .spawn(move || {
            let _com = ComStaGuard::init();
            let _ = set_default_endpoint(&id);
        })
        .is_ok()
}

fn set_default_endpoint(id: &str) -> windows::core::Result<()> {
    // SAFETY: Creates the sound settings' policy object and calls `SetDefaultEndpoint` through
    // its vtable, whose order `PolicyConfigVtbl` keeps; the interface is released by `policy`.
    unsafe {
        let client: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        let mut raw: *mut c_void = std::ptr::null_mut();
        client.query(&IID_POLICY_CONFIG, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw);
        let vtable = *(policy.as_raw() as *const *const PolicyConfigVtbl);
        let wide = to_wide_null(id);
        for role in [eConsole, eMultimedia, eCommunications] {
            ((*vtable).set_default_endpoint)(policy.as_raw(), PCWSTR(wide.as_ptr()), role).ok()?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Nearby sharing
// ---------------------------------------------------------------------------

const CDP_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\CDP");
/// Who Nearby sharing receives from: 0 off, 1 my devices only, 2 everyone nearby.
const NEAR_SHARE_VALUE: PCWSTR = w!("NearShareChannelUserAuthzPolicy");
/// The older switch for sharing between devices as a whole (0 off), written by some
/// versions of Windows next to the one above.
const CDP_SESSION_VALUE: PCWSTR = w!("CdpSessionUserAuthzPolicy");
const CDP_POLICY_SUBKEY: PCWSTR = w!(r"SOFTWARE\Policies\Microsoft\Windows\System");
/// Group policy that turns the Connected Devices Platform off (0) for the whole PC.
const CDP_POLICY_VALUE: PCWSTR = w!("EnableCdp");

/// The Nearby sharing setting a `NearShareChannelUserAuthzPolicy` value stands for; no value
/// is Windows' default, off.
pub(crate) fn nearby_from_policy(value: Option<u32>) -> NearbySharing {
    match value {
        Some(1) => NearbySharing::MyDevices,
        Some(2) => NearbySharing::Everyone,
        _ => NearbySharing::Off,
    }
}

/// The `NearShareChannelUserAuthzPolicy` value of a setting; `None` for `Unavailable`.
pub(crate) fn policy_from_nearby(sharing: NearbySharing) -> Option<u32> {
    match sharing {
        NearbySharing::Unavailable => None,
        NearbySharing::Off => Some(0),
        NearbySharing::MyDevices => Some(1),
        NearbySharing::Everyone => Some(2),
    }
}

fn read_dword(root: HKEY, subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut key = HKEY::default();
    // SAFETY: Opens a key for reading and closes it below.
    if unsafe { RegOpenKeyExW(root, subkey, Some(0), KEY_QUERY_VALUE, &mut key) }.is_err() {
        return None;
    }
    let mut data = 0u32;
    let mut len = 4u32;
    let mut kind = Default::default();
    // SAFETY: Reads at most four bytes into `data`.
    let read = unsafe {
        RegQueryValueExW(
            key,
            value,
            None,
            Some(&mut kind),
            Some((&mut data as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    };
    // SAFETY: `key` was opened above.
    let _ = unsafe { RegCloseKey(key) };
    (read.is_ok() && kind == REG_DWORD && len == 4).then_some(data)
}

fn write_dword(root: HKEY, subkey: PCWSTR, value: PCWSTR, data: u32) -> bool {
    let mut key = HKEY::default();
    // SAFETY: Opens (or makes) the user's key for writing and closes it below.
    let opened = unsafe {
        RegCreateKeyExW(
            root,
            subkey,
            None,
            None,
            Default::default(),
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if opened.is_err() {
        return false;
    }
    // SAFETY: Writes one DWORD to the key opened above, then closes it.
    let written =
        unsafe { RegSetValueExW(key, value, Some(0), REG_DWORD, Some(&data.to_le_bytes())) };
    let _ = unsafe { RegCloseKey(key) };
    written.is_ok()
}

/// Nearby sharing, given whether the PC has a Bluetooth radio (which it needs).
pub(super) fn nearby_sharing_with(bluetooth_available: bool) -> NearbySharing {
    let disabled_by_policy =
        read_dword(HKEY_LOCAL_MACHINE, CDP_POLICY_SUBKEY, CDP_POLICY_VALUE) == Some(0);
    if !bluetooth_available || disabled_by_policy {
        return NearbySharing::Unavailable;
    }
    nearby_from_policy(read_dword(HKEY_CURRENT_USER, CDP_SUBKEY, NEAR_SHARE_VALUE))
}

/// Windows' Nearby sharing setting (Settings > System > Nearby sharing): who may send to
/// this PC. `Unavailable` when the PC has no Bluetooth radio or a policy turns the
/// Connected Devices Platform off. Asks the radios: call it off the UI thread.
pub fn query_nearby_sharing() -> NearbySharing {
    nearby_sharing_with(query_bluetooth_state().0)
}

/// Sets who may send to this PC with Nearby sharing. `Unavailable` does nothing.
///
/// Best effort: Windows has no public call for this setting, so it is written where the
/// Settings app keeps it (`HKCU\Software\Microsoft\Windows\CurrentVersion\CDP`,
/// `NearShareChannelUserAuthzPolicy`), and turning sharing on also turns on
/// `CdpSessionUserAuthzPolicy` when that value is there and off. Settings and the next
/// [`query_nearby_sharing`] show the new value at once, but the Connected Devices Platform
/// service may only act on it once it reads its settings again (when it restarts, at the
/// latest at the next sign-in).
pub fn set_nearby_sharing(sharing: NearbySharing) {
    let Some(value) = policy_from_nearby(sharing) else {
        return;
    };
    if value > 0 && read_dword(HKEY_CURRENT_USER, CDP_SUBKEY, CDP_SESSION_VALUE) == Some(0) {
        let _ = write_dword(HKEY_CURRENT_USER, CDP_SUBKEY, CDP_SESSION_VALUE, 1);
    }
    let _ = write_dword(HKEY_CURRENT_USER, CDP_SUBKEY, NEAR_SHARE_VALUE, value);
}

// ---------------------------------------------------------------------------
// Cast and Task View
// ---------------------------------------------------------------------------

/// Presses Win and `vk` on a short-lived thread, a moment after the click that asked for it.
fn press_with_win(thread_name: &str, vk: u16) {
    let _ = std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            send_key_combo(vk, false, false, false, true);
        });
}

/// Opens Windows' Cast panel (Win+K). Its `ms-settings-connectabledevices:devicediscovery`
/// link goes through the Settings launcher, so the shortcut is used: it opens the same panel
/// on every Windows 11 build.
pub fn open_cast_flyout() {
    press_with_win("mako-cast", VK_K.0);
}

/// Opens Windows' Task View (Win+Tab).
pub fn open_task_view() {
    press_with_win("mako-task-view", VK_TAB.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, connected: bool) -> BluetoothDevice {
        BluetoothDevice {
            id: id.into(),
            name: name.into(),
            connected,
            kind: BluetoothKind::Other,
        }
    }

    /// A class of device from its major and minor classes.
    fn cod(major: u32, minor: u32) -> u32 {
        (major << 8) | (minor << 2)
    }

    #[test]
    fn class_of_device_names_audio_devices() {
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x01)),
            BluetoothKind::Headphones
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x02)),
            BluetoothKind::Headphones
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x06)),
            BluetoothKind::Headphones
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x05)),
            BluetoothKind::Speaker
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x07)),
            BluetoothKind::Speaker
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x0A)),
            BluetoothKind::Speaker
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x04, 0x04)),
            BluetoothKind::Other
        );
        // A real headset: services bits set above the major class (0x240404).
        assert_eq!(
            kind_from_class_of_device(0x0024_0404),
            BluetoothKind::Headphones
        );
    }

    #[test]
    fn class_of_device_names_peripherals() {
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x10)),
            BluetoothKind::Keyboard
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x20)),
            BluetoothKind::Mouse
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x30)),
            BluetoothKind::Keyboard
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x02)),
            BluetoothKind::Gamepad
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x01)),
            BluetoothKind::Gamepad
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x05, 0x05)),
            BluetoothKind::Other
        );
        // A real mouse (0x002580) and keyboard (0x002540).
        assert_eq!(kind_from_class_of_device(0x0000_2580), BluetoothKind::Mouse);
        assert_eq!(
            kind_from_class_of_device(0x0000_2540),
            BluetoothKind::Keyboard
        );
    }

    #[test]
    fn class_of_device_names_phones_and_computers() {
        assert_eq!(kind_from_class_of_device(0x005a_020c), BluetoothKind::Phone);
        assert_eq!(
            kind_from_class_of_device(cod(0x01, 0x03)),
            BluetoothKind::Computer
        );
        assert_eq!(
            kind_from_class_of_device(cod(0x08, 0x05)),
            BluetoothKind::Gamepad
        );
        assert_eq!(kind_from_class_of_device(0), BluetoothKind::Other);
        assert_eq!(
            kind_from_class_of_device(cod(0x1F, 0x00)),
            BluetoothKind::Other
        );
    }

    #[test]
    fn appearance_names_le_devices() {
        assert_eq!(kind_from_appearance(0x03C1), BluetoothKind::Keyboard);
        assert_eq!(kind_from_appearance(0x03C2), BluetoothKind::Mouse);
        assert_eq!(kind_from_appearance(0x03C9), BluetoothKind::Mouse);
        assert_eq!(kind_from_appearance(0x03C3), BluetoothKind::Gamepad);
        assert_eq!(kind_from_appearance(0x03C4), BluetoothKind::Gamepad);
        assert_eq!(kind_from_appearance(0x0040), BluetoothKind::Phone);
        assert_eq!(kind_from_appearance(0x0080), BluetoothKind::Computer);
        assert_eq!(kind_from_appearance(0x0841), BluetoothKind::Speaker);
        assert_eq!(kind_from_appearance(0x0941), BluetoothKind::Headphones);
        assert_eq!(kind_from_appearance(0x0943), BluetoothKind::Headphones);
        assert_eq!(kind_from_appearance(0x0A40), BluetoothKind::Headphones);
        assert_eq!(kind_from_appearance(0x0A81), BluetoothKind::Gamepad);
        assert_eq!(kind_from_appearance(0x00C0), BluetoothKind::Other);
        assert_eq!(kind_from_appearance(0), BluetoothKind::Other);
    }

    #[test]
    fn devices_sort_connected_first_then_by_name() {
        let mut devices = vec![
            device("c", "zeta", false),
            device("a", "Beta", true),
            device("d", "alpha", false),
            device("b", "alpha", true),
            device("e", "Alpha", false),
        ];
        sort_bluetooth_devices(&mut devices);
        let order: Vec<&str> = devices.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(order, ["b", "a", "d", "e", "c"]);
    }

    #[test]
    fn address_is_read_from_the_endpoint_id() {
        assert_eq!(
            bluetooth_address("Bluetooth#Bluetooth0c:54:15:aa:bb:cc-AC:80:0A:11:22:33"),
            Some("ac:80:0a:11:22:33".to_string())
        );
        assert_eq!(
            bluetooth_address("BluetoothLE#BluetoothLE0c:54:15:aa:bb:cc-ac:80:0a:11:22:33"),
            Some("ac:80:0a:11:22:33".to_string())
        );
        assert_eq!(bluetooth_address("Bluetooth#nothing"), None);
        assert_eq!(bluetooth_address("x-zz:80:0a:11:22:33"), None);
    }

    #[test]
    fn dual_mode_devices_are_listed_once_as_classic() {
        let container = GUID::from_u128(7);
        let le = FoundDevice {
            device: BluetoothDevice {
                id: "BluetoothLE#BluetoothLE00:00:00:00:00:01-aa:aa:aa:aa:aa:aa".into(),
                name: "Buds".into(),
                connected: true,
                kind: BluetoothKind::Headphones,
            },
            container: Some(container),
            classic: false,
        };
        let classic = FoundDevice {
            device: BluetoothDevice {
                id: "Bluetooth#Bluetooth00:00:00:00:00:01-bb:bb:bb:bb:bb:bb".into(),
                name: "Buds".into(),
                connected: false,
                kind: BluetoothKind::Other,
            },
            container: Some(container),
            classic: true,
        };
        let mouse = FoundDevice {
            device: BluetoothDevice {
                id: "BluetoothLE#BluetoothLE00:00:00:00:00:01-cc:cc:cc:cc:cc:cc".into(),
                name: "Mouse".into(),
                connected: false,
                kind: BluetoothKind::Mouse,
            },
            container: None,
            classic: false,
        };
        let merged = merge_found_devices(vec![le, mouse.clone(), classic]);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].classic);
        assert!(merged[0].device.id.starts_with("Bluetooth#"));
        assert!(merged[0].device.connected);
        assert_eq!(merged[0].device.kind, BluetoothKind::Headphones);
        assert_eq!(merged[1], mouse);
    }

    #[test]
    fn same_address_without_container_is_one_device() {
        let make = |id: &str, classic: bool| FoundDevice {
            device: device(id, "Pad", false),
            container: None,
            classic,
        };
        let merged = merge_found_devices(vec![
            make(
                "BluetoothLE#BluetoothLE00:00:00:00:00:01-dd:dd:dd:dd:dd:dd",
                false,
            ),
            make(
                "Bluetooth#Bluetooth00:00:00:00:00:01-DD:DD:DD:DD:DD:DD",
                true,
            ),
        ]);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].classic);
    }

    #[test]
    fn nearby_sharing_maps_to_and_from_the_registry() {
        assert_eq!(nearby_from_policy(None), NearbySharing::Off);
        assert_eq!(nearby_from_policy(Some(0)), NearbySharing::Off);
        assert_eq!(nearby_from_policy(Some(1)), NearbySharing::MyDevices);
        assert_eq!(nearby_from_policy(Some(2)), NearbySharing::Everyone);
        assert_eq!(nearby_from_policy(Some(9)), NearbySharing::Off);
        assert_eq!(policy_from_nearby(NearbySharing::Unavailable), None);
        for sharing in [
            NearbySharing::Off,
            NearbySharing::MyDevices,
            NearbySharing::Everyone,
        ] {
            assert_eq!(nearby_from_policy(policy_from_nearby(sharing)), sharing);
        }
    }

    #[test]
    fn policy_config_guids_match_their_published_strings() {
        assert_eq!(
            GUID::try_from("870af99c-171d-4f9e-af0d-e63df40c2bc9").ok(),
            Some(CLSID_POLICY_CONFIG_CLIENT)
        );
        assert_eq!(
            GUID::try_from("f8679f50-850a-41cf-9c72-430f290290c8").ok(),
            Some(IID_POLICY_CONFIG)
        );
        assert_eq!(
            GUID::try_from("8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c").ok(),
            Some(PKEY_DEVICE_CONTAINER_ID.fmtid)
        );
    }

    #[test]
    fn set_default_endpoint_is_the_fourteenth_slot() {
        assert_eq!(
            std::mem::offset_of!(PolicyConfigVtbl, set_default_endpoint),
            13 * std::mem::size_of::<usize>()
        );
    }

    #[test]
    fn unknown_devices_cannot_be_connected() {
        assert!(!set_bluetooth_device_connected("Bluetooth#nobody", true));
        assert!(!set_default_audio_output(""));
    }

    /// Reads, and prints, what the real PC has: the paired devices, how long the query took,
    /// Nearby sharing, and for every sound endpoint its container and the filter it is wired to.
    /// Changes nothing. Run by hand:
    /// `cargo test -p platform-windows --lib probe_bluetooth -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_bluetooth_devices() {
        let started = Instant::now();
        let devices = query_bluetooth_devices();
        let took = started.elapsed();
        let linked = AUDIO_LINKED.lock().unwrap().clone();
        for d in &devices {
            let audio = linked.iter().any(|(id, _)| id == &d.id);
            println!(
                "{:?} connected={} kind={:?} audio_linked={audio}",
                d.name, d.connected, d.kind
            );
        }
        println!(
            "devices={} audio_linked={} took_ms={}",
            devices.len(),
            linked.len(),
            took.as_millis()
        );
        println!("nearby={:?}", query_nearby_sharing());
        assert!(took <= BLUETOOTH_QUERY_BUDGET + Duration::from_millis(500));

        // The properties asked for exist: Windows refuses a query naming one it does not know.
        let selector = WinBluetoothDevice::GetDeviceSelectorFromPairingState(true).unwrap();
        let unknown: IIterable<HSTRING> =
            vec![HSTRING::from("System.Devices.Aep.Bluetooth.NoSuchThing")].into();
        assert!(
            DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
                &selector,
                &unknown,
                DeviceInformationKind::AssociationEndpoint,
            )
            .is_err()
        );
        assert!(start_paired_query(Ok(selector)).is_some());

        let _com = ComStaGuard::init();
        let walk = Instant::now();
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
        let endpoints =
            unsafe { enumerator.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL)) }
                .unwrap();
        let count = unsafe { endpoints.GetCount() }.unwrap();
        let (mut with_container, mut with_filter, mut with_ks) = (0, 0, 0);
        let mut containers = Vec::new();
        for index in 0..count {
            let endpoint = unsafe { endpoints.Item(index) }.unwrap();
            let container = endpoint_container(&endpoint);
            let filter = endpoint_filter_id(&endpoint);
            with_container += usize::from(container.is_some());
            with_filter += usize::from(filter.is_some());
            if let Some(filter) = &filter {
                let wide = to_wide_null(filter);
                let ks = unsafe {
                    enumerator
                        .GetDevice(PCWSTR(wide.as_ptr()))
                        .and_then(|f| f.Activate::<IKsControl>(CLSCTX_ALL, None))
                };
                with_ks += usize::from(ks.is_ok());
            }
            containers.extend(container);
        }
        let filters = bluetooth_audio_filters(&containers);
        println!(
            "endpoints={count} with_container={with_container} with_filter={with_filter} \
             with_ks_control={with_ks} filters_for_all_containers={} walk_ms={}",
            filters.len(),
            walk.elapsed().as_millis()
        );

        // The sound settings' policy object answers to the interface declared here. Nothing
        // is called on it.
        let client: IUnknown =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.unwrap();
        let mut raw: *mut c_void = std::ptr::null_mut();
        let found = unsafe { client.query(&IID_POLICY_CONFIG, &mut raw) };
        assert!(found.is_ok() && !raw.is_null());
        drop(unsafe { IUnknown::from_raw(raw) });
        println!("policy_config_interface=ok");
    }
}
