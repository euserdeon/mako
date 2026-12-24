//! Real Windows OS backends for the Mako top menu bar:
//! - Local clock & minute-boundary timing
//! - Battery status & Windows power plans (`GetSystemPowerStatus`, `powercfg`)
//! - Wi-Fi / Ethernet status, nearby network discovery & connection (`wlanapi`, `iphlpapi`, WinRT `Radio`)
//! - Core Audio volume, mute, and active output device listing (`IMMDeviceEnumerator`, `IAudioEndpointVolume`)
//! - Monitor DDC/CI brightness (`dxva2`)
//! - Bluetooth radio & Focus / Do Not Disturb state
//! - Paired Bluetooth devices, the default audio output, Nearby sharing, Cast and Task View
//!   (`devices`)
//! - Now Playing media controls (WinRT `GlobalSystemMediaTransportControlsSessionManager`)
//! - Active app tracking, top-edge touching / fullscreen probe, window tiling & shortcuts
//! - System info, power actions, clipboard copy, and Spotlight search index

use std::collections::{HashMap, HashSet};
use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::calendar::calendar_strings;
use shell_core::{
    ActiveAppInfo, ActiveAppWindow, AudioDevice, BatteryStatus, ControlCenterState, IconBitmap,
    Language, MediaPlaybackState, NetworkKind, NetworkStatus, PinnedApp, PowerMode, ScreenRect,
    SpotlightItem, SpotlightItemKind, WifiNetwork, WindowId, WindowInfo, display_name_from_exe,
    fold_latin_lower, normalize_app_id, should_show_in_dock, ui_strings,
};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, SessionsChangedEventArgs,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HANDLE, HGLOBAL, HLOCAL, HWND, LPARAM, LocalFree, PROPERTYKEY,
    RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
    WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList,
    WlanOpenHandle, WlanQueryInterface, wlan_interface_state_connected,
    wlan_intf_opcode_current_connection,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerSetActiveScheme, SYSTEM_POWER_STATUS,
    SetSuspendState,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RegCloseKey,
    RegCreateKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_TERMINATE, TerminateProcess,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
    VK_MEDIA_PREV_TRACK, VK_MENU, VK_N, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
    KNOWN_FOLDER_FLAG, SHCreateItemFromParsingName, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, PostMessageW, SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_THICKFRAME,
};
use windows::core::{BOOL, GUID, Interface, PCWSTR, PWSTR, w};

use crate::dpi::{MonitorEntry, all_monitors_metrics};
use crate::foreign_window::{Ask, ask_window, bring_window_forward_now};
use crate::probe_dwm_visual::capture_log;
use crate::system_tray::ScopedComGuard;
use crate::tracker::to_wide_null;

mod devices;
pub use devices::{
    open_cast_flyout, open_task_view, query_bluetooth_devices, query_nearby_sharing,
    set_bluetooth_device_connected, set_default_audio_output, set_nearby_sharing,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CF_UNICODETEXT: u32 = 13;
const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
const IF_OPER_STATUS_UP: i32 = 1;

// `PKEY_Device_FriendlyName`: `{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid 14
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c_254e_df1c_4efd_8020_67d1_46a8_50e0),
    pid: 14,
};

const GUID_POWER_SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const GUID_BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const GUID_HIGH_PERF: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);

/// Local wall-clock snapshot from Win32 `GetLocalTime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClockNow {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub weekday_sun0: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millisecond: u16,
}

impl LocalClockNow {
    pub fn now() -> Self {
        // SAFETY: `GetLocalTime` returns a plain value struct.
        let st = unsafe { GetLocalTime() };
        Self {
            year: i32::from(st.wYear),
            month: st.wMonth as u8,
            day: st.wDay as u8,
            weekday_sun0: st.wDayOfWeek as u8,
            hour: st.wHour as u8,
            minute: st.wMinute as u8,
            second: st.wSecond as u8,
            millisecond: st.wMilliseconds,
        }
    }

    /// Exact milliseconds until the next `:00` minute rollover (+35 ms margin so timer never fires early).
    pub fn ms_until_next_minute(&self) -> u32 {
        let elapsed_ms = u32::from(self.second) * 1000 + u32::from(self.millisecond);
        60_000u32.saturating_sub(elapsed_ms).saturating_add(35).clamp(250, 60_500)
    }

    /// Exact milliseconds until the next whole-second rollover (+20 ms margin so the timer never
    /// fires early and misses the second flip).
    pub fn ms_until_next_second(&self) -> u32 {
        1_000u32
            .saturating_sub(u32::from(self.millisecond))
            .saturating_add(20)
            .clamp(20, 1_050)
    }
}

/// System metadata shown in the *About Mako* Liquid Glass card.
#[derive(Debug, Clone)]
pub struct SystemInfoSnapshot {
    pub version: &'static str,
    pub os_name: String,
    pub cpu_summary: String,
    pub ram_summary: String,
    pub display_summary: String,
    pub render_backend: String,
}

pub fn query_system_info(display_rect: ScreenRect, dpi_scale: f32, gpu_active: bool) -> SystemInfoSnapshot {
    let cores = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);

    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` matches `MEMORYSTATUSEX`.
    let ram_gb = if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
        (mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0)).round() as u64
    } else {
        0
    };

    let os_name = query_windows_product_name().unwrap_or_else(|| "Windows 11".to_string());
    let scale_pct = (dpi_scale * 100.0).round() as u32;

    SystemInfoSnapshot {
        version: env!("CARGO_PKG_VERSION"),
        os_name,
        cpu_summary: format!("{cores} logical cores ({})", std::env::consts::ARCH),
        ram_summary: if ram_gb > 0 {
            format!("{ram_gb} GB RAM")
        } else {
            "—".to_string()
        },
        display_summary: format!("{} × {} ({scale_pct}%)", display_rect.width, display_rect.height),
        render_backend: if gpu_active {
            "TidalGlass GPU (DirectComposition / D3D11)".to_string()
        } else {
            "TidalGlass CPU (Layered Surface)".to_string()
        },
    }
}

fn query_windows_product_name() -> Option<String> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let mut hkey = HKEY::default();
    // SAFETY: Read-only query on CurrentVersion registry key.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    }
    .is_err()
    {
        return None;
    }
    let read_str = |name: PCWSTR| -> Option<String> {
        let mut len: u32 = 0;
        if unsafe { RegQueryValueExW(hkey, name, None, None, None, Some(&mut len)) }.is_err()
            || len < 2
        {
            return None;
        }
        let mut buf = vec![0u16; (len as usize) / 2 + 1];
        if unsafe {
            RegQueryValueExW(
                hkey,
                name,
                None,
                None,
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&mut len),
            )
        }
        .is_err()
        {
            return None;
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..nul]))
    };
    let build = read_str(w!("CurrentBuildNumber")).unwrap_or_default();
    let display = read_str(w!("DisplayVersion")).unwrap_or_default();
    let build_num: u32 = build.parse().unwrap_or(0);
    let win_ver = if build_num >= 22000 {
        "Windows 11"
    } else {
        "Windows 10"
    };
    // SAFETY: Closes opened key handle.
    let _ = unsafe { RegCloseKey(hkey) };
    if !display.is_empty() && !build.is_empty() {
        Some(format!("{win_ver} {display} (Build {build})"))
    } else {
        Some(win_ver.to_string())
    }
}

// ---------------------------------------------------------------------------
// Battery & Power Mode
// ---------------------------------------------------------------------------

/// Ultra-fast battery query (`GetSystemPowerStatus` only, ~0.002 ms, never spawns subprocesses).
pub fn query_battery_status_fast(power_mode: PowerMode) -> BatteryStatus {
    let mut sps = SYSTEM_POWER_STATUS::default();
    // SAFETY: Valid stack struct for `GetSystemPowerStatus`.
    if unsafe { GetSystemPowerStatus(&mut sps) }.is_err() {
        return BatteryStatus::default();
    }
    let present =
        (sps.BatteryFlag & 128) == 0 && sps.BatteryFlag != 255 && sps.BatteryLifePercent <= 100;
    let percent = if present {
        sps.BatteryLifePercent.min(100)
    } else {
        100
    };
    let ac_online = sps.ACLineStatus == 1;
    let charging = present && ((sps.BatteryFlag & 8) != 0 || (ac_online && percent < 100));
    let remaining_secs =
        if present && !ac_online && sps.BatteryLifeTime != u32::MAX && sps.BatteryLifeTime > 0 {
            Some(sps.BatteryLifeTime)
        } else {
            None
        };

    BatteryStatus {
        present,
        percent,
        ac_online,
        charging,
        remaining_secs,
        power_mode,
    }
}

pub fn query_battery_status() -> BatteryStatus {
    query_battery_status_fast(query_active_power_mode())
}

/// The power plan in use, read from the power API itself (well under a millisecond, where
/// running `powercfg` cost a process, a console host and a virus scan every time).
pub fn query_active_power_mode() -> PowerMode {
    let mut scheme: *mut GUID = std::ptr::null_mut();
    // SAFETY: The call allocates the GUID it writes `scheme` to; it is freed below.
    if unsafe { PowerGetActiveScheme(None, &mut scheme) } != ERROR_SUCCESS || scheme.is_null() {
        return PowerMode::Balanced;
    }
    // SAFETY: `scheme` points at the GUID the call allocated, freed once read.
    let mode = power_mode_of(unsafe { &*scheme });
    // SAFETY: As above; nothing reads `scheme` after this.
    let _ = unsafe { LocalFree(Some(HLOCAL(scheme.cast()))) };
    mode
}

/// The power mode a power plan is: one of the user's own counts as Balanced.
fn power_mode_of(scheme: &GUID) -> PowerMode {
    match *scheme {
        GUID_POWER_SAVER => PowerMode::PowerSaver,
        GUID_HIGH_PERF => PowerMode::HighPerformance,
        _ => PowerMode::Balanced,
    }
}

pub fn set_power_mode(mode: PowerMode) {
    let scheme = match mode {
        PowerMode::PowerSaver => GUID_POWER_SAVER,
        PowerMode::Balanced => GUID_BALANCED,
        PowerMode::HighPerformance => GUID_HIGH_PERF,
    };
    // SAFETY: `scheme` lives across the call, which only reads it.
    let _ = unsafe { PowerSetActiveScheme(None, Some(&scheme)) };
}

// ---------------------------------------------------------------------------
// Wi-Fi / Network
// ---------------------------------------------------------------------------

pub fn query_network_status(include_nearby: bool) -> NetworkStatus {
    let mut status = NetworkStatus::default();

    // 1. Try Windows Native Wi-Fi API (`wlanapi.dll`).
    let mut negotiated_ver = 0u32;
    let mut client = HANDLE::default();
    // SAFETY: Opens read-only WLAN handle; closed cleanly via `WlanCloseHandle` below.
    let open_rc = unsafe { WlanOpenHandle(2, None, &mut negotiated_ver, &mut client) };
    let mut wlan_answered = false;
    if open_rc == 0 && !client.is_invalid() {
        let mut iface_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: Valid WLAN client handle.
        if unsafe { WlanEnumInterfaces(client, None, &mut iface_list_ptr) } == 0
            && !iface_list_ptr.is_null()
        {
            wlan_answered = true;
            // SAFETY: Pointer returned by `WlanEnumInterfaces` with `dwNumberOfItems` entries.
            let num_ifaces = unsafe { (*iface_list_ptr).dwNumberOfItems } as usize;
            if num_ifaces > 0 {
                status.wifi_supported = true;
                let ifaces_ptr = unsafe { (*iface_list_ptr).InterfaceInfo.as_ptr() };
                for i in 0..num_ifaces {
                    let iface = unsafe { &*ifaces_ptr.add(i) };
                    let guid = iface.InterfaceGuid;

                    // Query active connection if connected.
                    if iface.isState == wlan_interface_state_connected {
                        status.wifi_enabled = true;
                        let mut data_size = 0u32;
                        let mut data_ptr: *mut c_void = std::ptr::null_mut();
                        // SAFETY: Queries current WLAN connection attributes.
                        if unsafe {
                            WlanQueryInterface(
                                client,
                                &guid,
                                wlan_intf_opcode_current_connection,
                                None,
                                &mut data_size,
                                &mut data_ptr,
                                None,
                            )
                        } == 0
                            && !data_ptr.is_null()
                        {
                            if data_size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                                // SAFETY: The buffer holds all of the structure.
                                let conn =
                                    unsafe { &*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES) };
                                let about = &conn.wlanAssociationAttributes;
                                let ssid_len = (about.dot11Ssid.uSSIDLength as usize)
                                    .min(about.dot11Ssid.ucSSID.len());
                                let ssid =
                                    String::from_utf8_lossy(&about.dot11Ssid.ucSSID[..ssid_len])
                                        .trim()
                                        .to_string();
                                let signal_pct = about.wlanSignalQuality.min(100) as u8;
                                status.kind = NetworkKind::Wifi { ssid, signal_pct };
                            }
                            // SAFETY: Buffer allocated by `WlanQueryInterface`, whatever its size.
                            unsafe { WlanFreeMemory(data_ptr) };
                        }
                    }

                    // Enumerate nearby available networks if requested for the popover.
                    if include_nearby {
                        let mut net_list_ptr: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
                        if unsafe {
                            WlanGetAvailableNetworkList(client, &guid, 0, None, &mut net_list_ptr)
                        } == 0
                            && !net_list_ptr.is_null()
                        {
                            status.wifi_enabled = true;
                            let count = unsafe { (*net_list_ptr).dwNumberOfItems } as usize;
                            let nets_ptr = unsafe { (*net_list_ptr).Network.as_ptr() };
                            let mut seen = HashSet::new();
                            for j in 0..count {
                                let net = unsafe { &*nets_ptr.add(j) };
                                let len = (net.dot11Ssid.uSSIDLength as usize)
                                    .min(net.dot11Ssid.ucSSID.len());
                                if len == 0 {
                                    continue;
                                }
                                let ssid = String::from_utf8_lossy(&net.dot11Ssid.ucSSID[..len])
                                    .trim()
                                    .to_string();
                                if ssid.is_empty() || !seen.insert(ssid.clone()) {
                                    continue;
                                }
                                let connected = (net.dwFlags & 1) != 0; // WLAN_AVAILABLE_NETWORK_CONNECTED
                                status.available_networks.push(WifiNetwork {
                                    ssid,
                                    signal_pct: net.wlanSignalQuality.min(100) as u8,
                                    secured: net.bSecurityEnabled.as_bool(),
                                    connected,
                                });
                            }
                            // SAFETY: Buffer allocated by `WlanGetAvailableNetworkList`.
                            unsafe { WlanFreeMemory(net_list_ptr.cast()) };
                        }
                    }
                }
            }
            // SAFETY: Buffer allocated by `WlanEnumInterfaces`.
            unsafe { WlanFreeMemory(iface_list_ptr.cast()) };
        }
        // SAFETY: Closes WLAN client handle.
        let _ = unsafe { WlanCloseHandle(client, None) };
    }

    // Sort nearby Wi-Fi networks: connected first, then strongest signal.
    status
        .available_networks
        .sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal_pct.cmp(&a.signal_pct)));
    status.available_networks.truncate(10);

    // Also query WinRT Wi-Fi radio state if WLAN didn't already confirm enabled. When WLAN
    // answered and lists no adapter at all (a wired desktop) there is no Wi-Fi radio to ask
    // about, and asking every refresh costs a WinRT round trip for nothing.
    let no_wifi_adapter = wlan_answered && !status.wifi_supported;
    if !status.wifi_enabled
        && !no_wifi_adapter
        && let Some((avail, on)) = query_radio_state(RadioKind::WiFi)
    {
        status.wifi_supported = status.wifi_supported || avail;
        status.wifi_enabled = on;
    }

    // 2. If not connected over Wi-Fi, check active wired Ethernet adapters.
    if matches!(status.kind, NetworkKind::Disconnected) && has_active_ethernet() {
        status.kind = NetworkKind::Ethernet;
    }

    status
}

fn has_active_ethernet() -> bool {
    let mut buf_len = 16 * 1024u32;
    let mut buf = vec![0u8; buf_len as usize];
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    // SAFETY: Queries active network adapters into our owned heap buffer.
    let mut rc = unsafe {
        GetAdaptersAddresses(
            0, // AF_UNSPEC
            flags,
            None,
            Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
            &mut buf_len,
        )
    };
    if rc == 111 {
        // ERROR_BUFFER_OVERFLOW
        buf.resize(buf_len as usize, 0);
        rc = unsafe {
            GetAdaptersAddresses(
                0,
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut buf_len,
            )
        };
    }
    if rc != 0 {
        return false;
    }
    let mut ptr = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !ptr.is_null() {
        // SAFETY: Linked list entries reside inside `buf`.
        let adapter = unsafe { &*ptr };
        if adapter.IfType == IF_TYPE_ETHERNET_CSMACD && adapter.OperStatus.0 == IF_OPER_STATUS_UP {
            // Skip virtual/loopback adapters with no unicast address.
            if !adapter.FirstUnicastAddress.is_null() {
                return true;
            }
        }
        ptr = adapter.Next;
    }
    false
}

pub fn connect_wifi_network(ssid: &str) {
    let ssid_owned = ssid.to_string();
    let _ = std::thread::Builder::new()
        .name("mako-wifi-connect".to_string())
        .spawn(move || {
            let arg = format!("name={ssid_owned}");
            let _ = Command::new("netsh")
                .args(["wlan", "connect", &arg])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        });
}

// ---------------------------------------------------------------------------
// WinRT Radios (Wi-Fi & Bluetooth toggles)
// ---------------------------------------------------------------------------

fn query_radio_state(kind: RadioKind) -> Option<(bool, bool)> {
    let op = Radio::GetRadiosAsync().ok()?;
    let radios = op.join().ok()?;
    for radio in radios {
        if radio.Kind().ok() == Some(kind) {
            let on = radio.State().ok() == Some(RadioState::On);
            return Some((true, on));
        }
    }
    Some((false, false))
}

pub fn set_wifi_enabled(enabled: bool) {
    let _ = std::thread::Builder::new()
        .name("mako-wifi-radio".to_string())
        .spawn(move || {
            if let Ok(op) = Radio::GetRadiosAsync()
                && let Ok(radios) = op.join()
            {
                for radio in radios {
                    if radio.Kind().ok() == Some(RadioKind::WiFi) {
                        let target = if enabled {
                            RadioState::On
                        } else {
                            RadioState::Off
                        };
                        if let Ok(set_op) = radio.SetStateAsync(target) {
                            let _ = set_op.join();
                        }
                    }
                }
            }
        });
}

pub fn query_bluetooth_state() -> (bool, bool) {
    query_radio_state(RadioKind::Bluetooth).unwrap_or((false, false))
}

pub fn set_bluetooth_enabled(enabled: bool) {
    let _ = std::thread::Builder::new()
        .name("mako-bt-radio".to_string())
        .spawn(move || {
            if let Ok(op) = Radio::GetRadiosAsync()
                && let Ok(radios) = op.join()
            {
                for radio in radios {
                    if radio.Kind().ok() == Some(RadioKind::Bluetooth) {
                        let target = if enabled {
                            RadioState::On
                        } else {
                            RadioState::Off
                        };
                        if let Ok(set_op) = radio.SetStateAsync(target) {
                            let _ = set_op.join();
                        }
                    }
                }
            }
        });
}

// ---------------------------------------------------------------------------
// Focus / Do Not Disturb (Windows Notifications ToastEnabled)
// ---------------------------------------------------------------------------

const NOTIF_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\PushNotifications");
const TOAST_VALUE: PCWSTR = w!("ToastEnabled");

pub fn query_dnd_enabled() -> bool {
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, NOTIF_SUBKEY, Some(0), KEY_QUERY_VALUE, &mut hkey) }
        .is_err()
    {
        return false;
    }
    let mut val: u32 = 1;
    let mut len: u32 = 4;
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            TOAST_VALUE,
            None,
            None,
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut len),
        )
    }
    .is_ok();
    let _ = unsafe { RegCloseKey(hkey) };
    ok && val == 0
}

pub fn set_dnd_enabled(dnd_on: bool) {
    let mut hkey = HKEY::default();
    if unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            NOTIF_SUBKEY,
            None,
            None,
            Default::default(),
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    }
    .is_err()
    {
        return;
    }
    let toast_enabled: u32 = if dnd_on { 0 } else { 1 };
    let bytes = toast_enabled.to_le_bytes();
    let _ = unsafe { RegSetValueExW(hkey, TOAST_VALUE, Some(0), REG_DWORD, Some(&bytes)) };
    let _ = unsafe { RegCloseKey(hkey) };
}

// ---------------------------------------------------------------------------
// Core Audio Volume, Mute & Output Devices
// ---------------------------------------------------------------------------

/// A string COM made for its caller, who has to free it.
fn take_com_string(made: PWSTR) -> String {
    // SAFETY: A terminated string of ours, read before it is freed, and freed once.
    unsafe {
        let string = made.to_string().unwrap_or_default();
        CoTaskMemFree(Some(made.0.cast()));
        string
    }
}

pub fn query_audio_state() -> (u8, bool, Vec<AudioDevice>) {
    let _com = ScopedComGuard::init();
    // SAFETY: Standard Core Audio `MMDeviceEnumerator` COM activation.
    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return (50, false, Vec::new());
    };

    let mut volume_pct = 50u8;
    let mut muted = false;
    let mut default_id = String::new();

    if let Ok(default_dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
        default_id = unsafe { default_dev.GetId() }.map(take_com_string).unwrap_or_default();
        if let Ok(ep_vol) = unsafe { default_dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
        {
            if let Ok(scalar) = unsafe { ep_vol.GetMasterVolumeLevelScalar() } {
                volume_pct = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
            }
            if let Ok(m) = unsafe { ep_vol.GetMute() } {
                muted = m.as_bool();
            }
        }
    }

    let mut devices = Vec::new();
    if let Ok(collection) = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        && let Ok(count) = unsafe { collection.GetCount() }
    {
        for i in 0..count.min(8) {
            if let Ok(dev) = unsafe { collection.Item(i) } {
                let id = unsafe { dev.GetId() }.map(take_com_string).unwrap_or_default();
                let mut name = String::new();
                if let Ok(store) = unsafe { dev.OpenPropertyStore(STGM_READ) }
                    && let Ok(mut pv) = unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) }
                {
                    name = pv.to_string();
                    let _ = unsafe { PropVariantClear(&mut pv) };
                }
                if name.is_empty() {
                    name = format!("Audio Output {}", i + 1);
                }
                devices.push(AudioDevice {
                    is_default: !default_id.is_empty() && id == default_id,
                    id,
                    name,
                });
            }
        }
    }

    (volume_pct, muted, devices)
}

pub fn set_master_volume(percent: u8) {
    let _com = ScopedComGuard::init();
    let scalar = (f32::from(percent.min(100)) / 100.0).clamp(0.0, 1.0);
    if let Ok(enumerator) =
        unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        && let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        && let Ok(ep_vol) = unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
    {
        let _ = unsafe { ep_vol.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) };
        if percent > 0 {
            let _ = unsafe { ep_vol.SetMute(false, std::ptr::null()) };
        }
    }
}

pub fn set_master_mute(muted: bool) {
    let _com = ScopedComGuard::init();
    if let Ok(enumerator) =
        unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        && let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        && let Ok(ep_vol) = unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
    {
        let _ = unsafe { ep_vol.SetMute(muted, std::ptr::null()) };
    }
}

// ---------------------------------------------------------------------------
// Screen Brightness (DDC/CI Physical Monitor API)
// ---------------------------------------------------------------------------

pub fn query_monitor_brightness(hmon_raw: isize) -> Option<u8> {
    if hmon_raw == 0 {
        return None;
    }
    let hmon = HMONITOR(hmon_raw as *mut c_void);
    let mut count = 0u32;
    // SAFETY: Queries physical monitor count for `hmon`.
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_err() || count == 0 {
        return None;
    }
    let mut mons = vec![PHYSICAL_MONITOR::default(); count as usize];
    if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut mons) }.is_err() {
        return None;
    }
    let mut min_b = 0u32;
    let mut cur_b = 0u32;
    let mut max_b = 0u32;
    let ok = unsafe { GetMonitorBrightness(mons[0].hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b) } != 0;
    let _ = unsafe { DestroyPhysicalMonitors(&mons) };
    if ok && max_b > min_b {
        let pct = ((cur_b.saturating_sub(min_b)) as f32 / (max_b - min_b) as f32 * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        Some(pct)
    } else {
        None
    }
}

/// A value handed from one thread to another where only the latest matters: putting a new one
/// replaces any the other side has not taken yet.
struct Latest<T> {
    slot: Mutex<Option<T>>,
    wake: Condvar,
}

impl<T> Latest<T> {
    const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            wake: Condvar::new(),
        }
    }

    fn put(&self, value: T) {
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
        self.wake.notify_one();
    }

    /// The latest value, waiting for one; `None` once `timeout` passes with none.
    fn take(&self, timeout: Option<Duration>) -> Option<T> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(value) = slot.take() {
                return Some(value);
            }
            slot = match timeout {
                Some(timeout) => {
                    let (mut slot, waited) = self
                        .wake
                        .wait_timeout(slot, timeout)
                        .unwrap_or_else(PoisonError::into_inner);
                    if waited.timed_out() {
                        return slot.take();
                    }
                    slot
                }
                None => self.wake.wait(slot).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

/// The brightness asked for last (`HMONITOR`, percent), for the brightness worker.
static BRIGHTNESS_REQUEST: Latest<(isize, u8)> = Latest::new();
static BRIGHTNESS_WORKER: Once = Once::new();

/// Sets the brightness of the display `hmon_raw` over DDC/CI, without blocking.
///
/// DDC/CI is slow (tens of milliseconds a command, one at a time on the monitor's bus), so a
/// slider drag asks far faster than a monitor can follow. One worker writes the values in turn
/// and only ever the latest one asked for: a fast drag never queues up stale writes, and the
/// display lands on where the slider stopped.
pub fn set_monitor_brightness(hmon_raw: isize, percent: u8) {
    if hmon_raw == 0 {
        return;
    }
    BRIGHTNESS_REQUEST.put((hmon_raw, percent.min(100)));
    BRIGHTNESS_WORKER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("mako-brightness".to_string())
            .spawn(brightness_worker);
    });
}

/// Writes the latest brightness asked for. The display's handles and range stay open through
/// a drag and close a few seconds after the last write, then the worker sleeps until asked.
fn brightness_worker() {
    let mut open: Option<BrightnessTarget> = None;
    loop {
        let timeout = open.is_some().then_some(Duration::from_secs(3));
        let Some((hmon_raw, percent)) = BRIGHTNESS_REQUEST.take(timeout) else {
            open = None;
            continue;
        };
        if open
            .as_ref()
            .is_none_or(|target| target.hmon_raw != hmon_raw)
        {
            open = BrightnessTarget::open(hmon_raw);
        }
        if open.as_ref().is_some_and(|target| !target.set(percent)) {
            // The display may have gone away or been re-enumerated: open it afresh next time.
            open = None;
        }
    }
}

/// A display's physical monitor and its brightness range, held open between writes.
struct BrightnessTarget {
    hmon_raw: isize,
    monitors: Vec<PHYSICAL_MONITOR>,
    min: u32,
    max: u32,
}

impl BrightnessTarget {
    fn open(hmon_raw: isize) -> Option<Self> {
        let hmon = HMONITOR(hmon_raw as *mut c_void);
        let mut count = 0u32;
        // SAFETY: Queries the physical monitors behind `hmon`; the handles are destroyed on drop.
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_err()
            || count == 0
        {
            return None;
        }
        let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
        if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut monitors) }.is_err() {
            return None;
        }
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        let read = unsafe {
            GetMonitorBrightness(monitors[0].hPhysicalMonitor, &mut min, &mut cur, &mut max)
        } != 0;
        let target = Self {
            hmon_raw,
            monitors,
            min,
            max,
        };
        (read && max > min).then_some(target)
    }

    /// Writes `percent`; `false` if the monitor refused it.
    fn set(&self, percent: u8) -> bool {
        let span = (self.max - self.min) as f32;
        let value = self.min + (span * f32::from(percent.min(100)) / 100.0).round() as u32;
        // SAFETY: The handle stays valid until `self` is dropped.
        unsafe { SetMonitorBrightness(self.monitors[0].hPhysicalMonitor, value) != 0 }
    }
}

impl Drop for BrightnessTarget {
    fn drop(&mut self) {
        // SAFETY: These handles came from `GetPhysicalMonitorsFromHMONITOR` and are freed once.
        let _ = unsafe { DestroyPhysicalMonitors(&self.monitors) };
    }
}

#[cfg(test)]
mod brightness_tests {
    use super::*;

    #[test]
    fn the_desktops_own_windows_are_told_by_class_and_nothing_else_is() {
        let wide = |name: &str| name.encode_utf16().collect::<Vec<u16>>();
        for name in DESKTOP_SHELL_CLASSES {
            assert!(is_desktop_shell_class(&wide(name)), "{name}");
        }
        // As the name was matched before: whole, and to the letter's case.
        for name in [
            "",
            "Progma",
            "Progman2",
            "progman",
            "Chrome_WidgetWin_1",
            "WorkerW ",
            "Shell_TrayWnd_",
        ] {
            assert!(!is_desktop_shell_class(&wide(name)), "{name:?}");
        }
        // A name that is not text at all is no shell's either.
        assert!(!is_desktop_shell_class(&[0xD800, 0x0050]));
    }

    #[test]
    fn a_power_plan_is_read_by_its_guid_and_ones_own_plan_counts_as_balanced() {
        assert_eq!(power_mode_of(&GUID_POWER_SAVER), PowerMode::PowerSaver);
        assert_eq!(power_mode_of(&GUID_HIGH_PERF), PowerMode::HighPerformance);
        assert_eq!(power_mode_of(&GUID_BALANCED), PowerMode::Balanced);
        let own = GUID::from_u128(0x1234_5678_9abc_def0_1234_5678_9abc_def0);
        assert_eq!(power_mode_of(&own), PowerMode::Balanced);
        // The same plans as `powercfg /list` prints them.
        assert_eq!(
            format!("{GUID_POWER_SAVER:?}").to_ascii_lowercase(),
            "a1841308-3541-4fab-bc81-f71556f20b4a"
        );
    }

    #[test]
    fn a_wide_cover_is_cropped_to_its_centre_square() {
        // A 16:9 video frame: red bars either side of a green centre.
        let (w, h) = (16u32, 9u32);
        let px = (0..w * h)
            .map(|i| {
                let x = i % w;
                if (3..13).contains(&x) {
                    0xFF00_FF00
                } else {
                    0xFFFF_0000
                }
            })
            .collect();
        let art = square_cover(&IconBitmap::new(w, h, px), 160);
        assert_eq!((art.width, art.height), (9, 9));
        assert!(art.bgra_premul.iter().all(|&p| p == 0xFF00_FF00));
    }

    /// Reads the real player (no window, no input): `cargo test live_media -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_media_reads_the_player() {
        let mgr = media_manager();
        let sessions = mgr.as_ref().and_then(|m| m.GetSessions().ok()).map(|l| {
            l.into_iter()
                .map(|x| {
                    x.SourceAppUserModelId()
                        .map(|s| s.to_string_lossy())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        });
        println!("manager={} sessions={sessions:?}", mgr.is_some());
        let media = query_media_playback();
        println!(
            "active={} playing={} title={:?} artist={:?} cover={:?}",
            media.active,
            media.playing,
            media.title,
            media.artist,
            media.thumbnail.as_ref().map(|t| (t.width, t.height)),
        );
    }

    /// The title comes first, with the old cover, and the new one some time after it.
    #[test]
    fn a_new_track_waits_for_its_own_cover() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let decode = |bytes: &[u8]| Some(IconBitmap::new(1, 1, vec![u32::from(bytes[0])]));
        let shade = |art: Option<IconBitmap>| art.map(|art| art.bgra_premul[0]);
        let mut keeper = CoverKeeper(None);
        assert_eq!(shade(keeper.cover_of("a", 1, at(0), || Some(vec![7]), decode)), Some(7));
        assert_eq!(keeper.ask_again_in(at(0)), None, "its own");
        let unread = || -> Option<Vec<u8>> { panic!("read again for nothing") };
        assert_eq!(shade(keeper.cover_of("a", 1, at(50), unread, decode)), Some(7));

        // The next song: still the last one's cover, so it is asked for again, and then comes.
        assert_eq!(shade(keeper.cover_of("b", 2, at(9000), || Some(vec![7]), decode)), Some(7));
        assert!(keeper.ask_again_in(at(9000)).is_some());
        assert_eq!(shade(keeper.cover_of("b", 2, at(9250), || Some(vec![8]), decode)), Some(8));
        assert_eq!(keeper.ask_again_in(at(9250)), None);
        // One that comes later still, said so by the player.
        assert_eq!(shade(keeper.cover_of("b", 3, at(9900), || Some(vec![9]), decode)), Some(9));

        // The same album: the same cover, which is its own once it has not changed for a while.
        assert_eq!(shade(keeper.cover_of("c", 4, at(20_000), || Some(vec![9]), decode)), Some(9));
        assert!(keeper.ask_again_in(at(21_000)).is_some());
        assert_eq!(keeper.ask_again_in(at(24_000)), None);

        // One without any: the last one's goes.
        assert_eq!(shade(keeper.cover_of("d", 5, at(30_000), || None, decode)), Some(9));
        assert_eq!(shade(keeper.cover_of("d", 5, at(30_900), || None, decode)), None);
    }

    #[test]
    fn a_large_cover_is_scaled_to_the_requested_side() {
        let art = square_cover(
            &IconBitmap::new(320, 320, vec![0xFF12_3456; 320 * 320]),
            160,
        );
        assert_eq!((art.width, art.height), (160, 160));
        assert_eq!(art.bgra_premul.len(), 160 * 160);
    }

    #[test]
    fn only_the_latest_request_is_taken() {
        let latest = Latest::new();
        for percent in [10u8, 40, 75] {
            latest.put(percent);
        }
        assert_eq!(latest.take(Some(Duration::ZERO)), Some(75));
        assert_eq!(latest.take(Some(Duration::from_millis(5))), None);
    }

    #[test]
    fn a_waiting_taker_wakes_for_a_request() {
        static LATEST: Latest<u8> = Latest::new();
        let taker = std::thread::spawn(|| LATEST.take(Some(Duration::from_secs(5))));
        std::thread::sleep(Duration::from_millis(20));
        LATEST.put(42);
        assert_eq!(taker.join().unwrap(), Some(42));
    }
}

// ---------------------------------------------------------------------------
// Now Playing Media (WinRT SMTC)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Previous,
}

/// The cover art is decoded this large (pixels, square): sharp in Control Center at 200%.
const MEDIA_ART_PX: u32 = 160;
/// After a play/pause or skip, re-read once this soon in case a legacy player omits SMTC events.
const MEDIA_SETTLE: Duration = Duration::from_millis(280);

/// The cover of what plays, decoded once rather than on every read.
static MEDIA_COVER: Mutex<CoverKeeper> = Mutex::new(CoverKeeper(None));
/// Goes up whenever a player says what it plays changed, its cover perhaps.
static MEDIA_NEWS: AtomicU64 = AtomicU64::new(0);

/// How long a new track's cover may take to come: until then it is asked for again now and then.
const COVER_DUE: Duration = Duration::from_secs(4);
/// How long the one before stays up meanwhile, when there is none at all.
const COVER_HOLD: Duration = Duration::from_millis(700);

/// Keeps the cover of what plays. Players tell the new title first and the new cover some time
/// after it, and answer with the old one in between: what they answer for a new track is only its
/// own once it is another picture than the last, or once that has not changed for long enough (the
/// next song of the same album).
struct CoverKeeper(Option<KeptCover>);

struct KeptCover {
    track: String,
    since: Instant,
    /// `MEDIA_NEWS` when it was last read.
    news: u64,
    /// What was read last, and for the track before (`0`: nothing).
    read: u64,
    before: u64,
    art: Option<IconBitmap>,
}

impl KeptCover {
    fn is_settled(&self, now: Instant) -> bool {
        now.duration_since(self.since) >= COVER_DUE
            || (self.art.is_some() && self.read != self.before)
    }
}

impl CoverKeeper {
    /// The cover of `track`, read again unless what is kept is known to be its own.
    fn cover_of(
        &mut self,
        track: &str,
        news: u64,
        now: Instant,
        read: impl FnOnce() -> Option<Vec<u8>>,
        decode: impl FnOnce(&[u8]) -> Option<IconBitmap>,
    ) -> Option<IconBitmap> {
        let same = self.0.as_ref().is_some_and(|kept| kept.track == track);
        if !same {
            let last = self.0.take();
            let read = last.as_ref().map_or(0, |last| last.read);
            self.0 = Some(KeptCover {
                track: track.to_owned(),
                since: now,
                news,
                read,
                before: read,
                art: last.and_then(|last| last.art),
            });
        }
        let kept = self.0.as_mut()?;
        if same && kept.news == news && kept.is_settled(now) {
            return kept.art.clone();
        }
        kept.news = news;
        match read() {
            Some(bytes) => {
                let mut hasher = DefaultHasher::new();
                bytes.hash(&mut hasher);
                let mark = hasher.finish().max(1);
                if (mark != kept.read || kept.art.is_none())
                    && let Some(art) = decode(&bytes)
                {
                    (kept.art, kept.read) = (Some(art), mark);
                }
            }
            None if now.duration_since(kept.since) >= COVER_HOLD => {
                (kept.art, kept.read) = (None, 0);
            }
            None => {}
        }
        kept.art.clone()
    }

    /// When to ask for the cover again, while what is kept may still be the last track's.
    fn ask_again_in(&self, now: Instant) -> Option<Duration> {
        let kept = self.0.as_ref().filter(|kept| !kept.is_settled(now))?;
        let early = now.duration_since(kept.since) < Duration::from_secs(1);
        Some(Duration::from_millis(if early { 250 } else { 1000 }))
    }
}

fn media_cover_keeper() -> std::sync::MutexGuard<'static, CoverKeeper> {
    MEDIA_COVER.lock().unwrap_or_else(PoisonError::into_inner)
}

fn media_manager() -> Option<GlobalSystemMediaTransportControlsSessionManager> {
    GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .ok()?
        .join()
        .ok()
}

fn session_playing(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
}

/// The session to show: one that is playing (a paused tab can still be Windows' "current"
/// session while music plays in another app), else Windows' current session.
fn media_session(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let current = mgr.GetCurrentSession().ok();
    if current.as_ref().is_some_and(session_playing) {
        return current;
    }
    let sessions: Vec<_> =
        mgr.GetSessions().ok().map(|list| list.into_iter().collect()).unwrap_or_default();
    if let Some(playing) = sessions.iter().find(|session| session_playing(session)) {
        return Some(playing.clone());
    }
    // With none playing, the one that did last: a voice message heard meanwhile makes its app
    // Windows' current one, and the song that was paused is still what is gone on with.
    let last = LAST_PLAYED.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let last = sessions.into_iter().find(|session| last.is_some() && app_of(session) == last);
    last.or(current)
}

/// The app of the session that was playing when last asked.
static LAST_PLAYED: Mutex<Option<String>> = Mutex::new(None);

fn app_of(session: &GlobalSystemMediaTransportControlsSession) -> Option<String> {
    session.SourceAppUserModelId().ok().map(|app| app.to_string_lossy())
}

/// Where what plays is, and how long it is, in seconds. Nothing for a live one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MediaTimeline {
    pub at: f32,
    pub length: f32,
    pub read: Instant,
    pub playing: bool,
}

impl MediaTimeline {
    /// Where it is by `now`, counted from when it was read.
    pub fn at(&self, now: Instant) -> f32 {
        let since = if self.playing { now.duration_since(self.read).as_secs_f32() } else { 0.0 };
        (self.at + since).clamp(0.0, self.length)
    }
}

const TICKS_PER_SECOND: f64 = 10_000_000.0;

pub(crate) fn query_media_timeline() -> Option<MediaTimeline> {
    let session = media_session(&media_manager()?)?;
    let line = session.GetTimelineProperties().ok()?;
    let seconds = |ticks: i64| ticks as f64 / TICKS_PER_SECOND;
    let start = seconds(line.StartTime().ok()?.duration);
    let length = seconds(line.EndTime().ok()?.duration) - start;
    if length < 1.0 {
        return None;
    }
    let playing = session_playing(&session);
    // The player says where it was when it last said so, not where it is.
    let mut at = seconds(line.Position().ok()?.duration) - start;
    if playing && let Ok(said) = line.LastUpdatedTime() {
        // From 1601 on, as a `FILETIME`.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64() + 11_644_473_600.0);
        let since = now - seconds(said.universal_time);
        // One that never says has a time of long ago.
        if (0.0..length).contains(&since) {
            at += since;
        }
    }
    Some(MediaTimeline {
        at: at.clamp(0.0, length) as f32,
        length: length as f32,
        read: Instant::now(),
        playing,
    })
}

/// Goes on from `seconds` in, if the player lets others do that.
pub(crate) fn seek_media(seconds: f32) {
    // The tests press Play too, and are not to stop what the person is listening to.
    if cfg!(test) {
        return;
    }
    if let Some(session) = media_manager().and_then(|manager| media_session(&manager))
        && let Ok(line) = session.GetTimelineProperties()
        && let Ok(start) = line.StartTime()
        && let Ok(asked) = session.TryChangePlaybackPositionAsync(
            start.duration + (f64::from(seconds) * TICKS_PER_SECOND) as i64,
        )
    {
        let _ = asked.join();
    }
}

pub fn query_media_playback() -> MediaPlaybackState {
    media_manager()
        .map(|mgr| query_media_with(&mgr))
        .unwrap_or_default()
}

fn query_media_with(mgr: &GlobalSystemMediaTransportControlsSessionManager) -> MediaPlaybackState {
    let Some(session) = media_session(mgr) else {
        return MediaPlaybackState::default();
    };
    let playing = session_playing(&session);
    if playing {
        *LAST_PLAYED.lock().unwrap_or_else(PoisonError::into_inner) = app_of(&session);
    }
    let props = session
        .TryGetMediaPropertiesAsync()
        .ok()
        .and_then(|op| op.join().ok());
    let text = |get: fn(
        &GlobalSystemMediaTransportControlsSessionMediaProperties,
    ) -> windows::core::Result<windows::core::HSTRING>| {
        props
            .as_ref()
            .and_then(|p| get(p).ok())
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    };
    let title = text(GlobalSystemMediaTransportControlsSessionMediaProperties::Title);
    let artist = text(GlobalSystemMediaTransportControlsSessionMediaProperties::Artist);
    let album = text(GlobalSystemMediaTransportControlsSessionMediaProperties::AlbumTitle);
    let active = !title.trim().is_empty() || playing;
    let thumbnail = match &props {
        Some(props) if active => media_cover(props, &format!("{title}\u{1f}{artist}\u{1f}{album}")),
        _ => None,
    };
    MediaPlaybackState {
        active,
        playing,
        title,
        artist,
        thumbnail,
    }
}

/// The track's cover art as a square, premultiplied bitmap (`CoverKeeper`).
fn media_cover(
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
    track: &str,
) -> Option<IconBitmap> {
    let news = MEDIA_NEWS.load(Ordering::Acquire);
    media_cover_keeper().cover_of(
        track,
        news,
        Instant::now(),
        || read_media_cover(props),
        decode_media_cover,
    )
}

/// The cover as the player gives it: an encoded picture.
fn read_media_cover(
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    read_picture(&props.Thumbnail().ok()?)
}

/// The bytes of a picture an app hands over: an encoded one.
pub(crate) fn read_picture(
    source: &impl windows::core::Interface,
) -> Option<Vec<u8>> {
    let source: IRandomAccessStreamReference = source.cast().ok()?;
    let stream = source.OpenReadAsync().ok()?.join().ok()?;
    let size = u32::try_from(stream.Size().ok()?).ok()?;
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(size).ok()?.join().ok()?;
    let mut encoded = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut encoded).ok()?;
    Some(encoded)
}

fn decode_media_cover(encoded: &[u8]) -> Option<IconBitmap> {
    decode_picture(encoded)
}

/// An encoded picture as a square, premultiplied bitmap.
pub(crate) fn decode_picture(encoded: &[u8]) -> Option<IconBitmap> {
    // WIC needs COM on this thread, which may have none, or the other kind.
    let _com = ScopedComGuard::init();
    let fitted =
        crate::finder_fs::decode_wic_bytes_scaled(encoded, MEDIA_ART_PX * 2, MEDIA_ART_PX * 2)
            .ok()?;
    Some(square_cover(&fitted, MEDIA_ART_PX))
}

/// Crops the centre square of `art` (a video's 16:9 frame, say) and scales it to `side`.
fn square_cover(art: &IconBitmap, side: u32) -> IconBitmap {
    let (w, h) = (art.width as usize, art.height as usize);
    let crop = w.min(h).max(1);
    let (x0, y0) = ((w - crop.min(w)) / 2, (h - crop.min(h)) / 2);
    let side = side.min(crop as u32).max(1) as usize;
    let mut px = Vec::with_capacity(side * side);
    for y in 0..side {
        let sy = (y0 + y * crop / side).min(h.saturating_sub(1));
        for x in 0..side {
            let sx = (x0 + x * crop / side).min(w.saturating_sub(1));
            px.push(art.bgra_premul.get(sy * w + sx).copied().unwrap_or(0));
        }
    }
    IconBitmap::new(side as u32, side as u32, px)
}

/// Keeps what is playing current while Control Center is open using WinRT SMTC events
/// (`CurrentSessionChanged`, `SessionsChanged`, `MediaPropertiesChanged`, `PlaybackInfoChanged`)
/// with 0 idle polling. Dropping it unregisters all handlers and stops the thread.
pub struct MediaWatcher {
    shared: Arc<(Mutex<MediaWatch>, Condvar)>,
}

#[derive(Default)]
struct MediaWatch {
    latest: Option<MediaPlaybackState>,
    dirty: bool,
    sessions_dirty: bool,
    settle_at: Option<Instant>,
    stopped: bool,
    /// Called on the watcher's thread whenever `latest` is set (`MediaWatcher::on_change`).
    notify: Option<Box<dyn Fn() + Send>>,
}

impl MediaWatcher {
    /// Starts watching; `shown` is what the panel shows now, so only changes are handed over.
    pub fn start(shown: MediaPlaybackState) -> Self {
        let shared = Arc::new((
            Mutex::new(MediaWatch {
                dirty: true,
                sessions_dirty: true,
                ..MediaWatch::default()
            }),
            Condvar::new(),
        ));
        let worker = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("mako-media-watch".to_string())
            .spawn(move || media_watch_loop(&worker, shown));
        Self { shared }
    }

    /// The newest state, if it changed since the last call.
    pub fn take(&self) -> Option<MediaPlaybackState> {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .latest
            .take()
    }

    /// Calls `notify` (on the watcher's thread) whenever a new state is ready to `take`, so the
    /// one watching need not poll for it. If an initial change already arrived, fires at once.
    pub fn on_change(&self, notify: impl Fn() + Send + 'static) {
        let (lock, _) = &*self.shared;
        let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if watch.stopped {
            return;
        }
        let has_pending = watch.latest.is_some();
        watch.notify = Some(Box::new(notify));
        if has_pending && let Some(cb) = &watch.notify {
            cb();
        }
    }

    /// Schedules a single post-command settle check in case a fallback media-key player does not
    /// emit SMTC events immediately.
    pub fn kick(&self) {
        let (lock, cv) = &*self.shared;
        lock.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .settle_at = Some(Instant::now() + MEDIA_SETTLE);
        cv.notify_one();
    }
}

impl Drop for MediaWatcher {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
        watch.stopped = true;
        // Whoever was told of changes is going away with it.
        watch.notify = None;
        drop(watch);
        cv.notify_one();
    }
}

struct SmtcManagerSub {
    mgr: GlobalSystemMediaTransportControlsSessionManager,
    current_token: Option<i64>,
    sessions_token: Option<i64>,
}

impl SmtcManagerSub {
    fn subscribe(
        mgr: GlobalSystemMediaTransportControlsSessionManager,
        shared: &Arc<(Mutex<MediaWatch>, Condvar)>,
    ) -> Self {
        let s1 = Arc::clone(shared);
        let current_token = mgr
            .CurrentSessionChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                CurrentSessionChangedEventArgs,
            >::new(move |_, _| {
                let (lock, cv) = &*s1;
                let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
                watch.dirty = true;
                watch.sessions_dirty = true;
                cv.notify_one();
                Ok(())
            }))
            .ok();
        let s2 = Arc::clone(shared);
        let sessions_token = mgr
            .SessionsChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSessionManager,
                SessionsChangedEventArgs,
            >::new(move |_, _| {
                let (lock, cv) = &*s2;
                let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
                watch.dirty = true;
                watch.sessions_dirty = true;
                cv.notify_one();
                Ok(())
            }))
            .ok();
        Self {
            mgr,
            current_token,
            sessions_token,
        }
    }
}

impl Drop for SmtcManagerSub {
    fn drop(&mut self) {
        if let Some(tok) = self.current_token.take() {
            let _ = self.mgr.RemoveCurrentSessionChanged(tok);
        }
        if let Some(tok) = self.sessions_token.take() {
            let _ = self.mgr.RemoveSessionsChanged(tok);
        }
    }
}

#[derive(Default)]
struct SmtcSessionSubs {
    entries: Vec<(
        GlobalSystemMediaTransportControlsSession,
        Option<i64>,
        Option<i64>,
    )>,
}

impl SmtcSessionSubs {
    fn clear(&mut self) {
        for (session, props_tok, info_tok) in self.entries.drain(..) {
            if let Some(tok) = props_tok {
                let _ = session.RemoveMediaPropertiesChanged(tok);
            }
            if let Some(tok) = info_tok {
                let _ = session.RemovePlaybackInfoChanged(tok);
            }
        }
    }

    fn refresh(
        &mut self,
        mgr: &GlobalSystemMediaTransportControlsSessionManager,
        shared: &Arc<(Mutex<MediaWatch>, Condvar)>,
    ) {
        self.clear();
        let mut sessions: Vec<GlobalSystemMediaTransportControlsSession> = mgr
            .GetSessions()
            .ok()
            .map(|list| list.into_iter().collect())
            .unwrap_or_default();
        if sessions.is_empty()
            && let Ok(current) = mgr.GetCurrentSession()
        {
            sessions.push(current);
        }
        for session in sessions {
            let s1 = Arc::clone(shared);
            let props_tok = session
                .MediaPropertiesChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    MediaPropertiesChangedEventArgs,
                >::new(move |_, _| {
                    MEDIA_NEWS.fetch_add(1, Ordering::AcqRel);
                    let (lock, cv) = &*s1;
                    lock.lock().unwrap_or_else(PoisonError::into_inner).dirty = true;
                    cv.notify_one();
                    Ok(())
                }))
                .ok();
            let s2 = Arc::clone(shared);
            let info_tok = session
                .PlaybackInfoChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSession,
                    PlaybackInfoChangedEventArgs,
                >::new(move |_, _| {
                    let (lock, cv) = &*s2;
                    lock.lock().unwrap_or_else(PoisonError::into_inner).dirty = true;
                    cv.notify_one();
                    Ok(())
                }))
                .ok();
            self.entries.push((session, props_tok, info_tok));
        }
    }
}

impl Drop for SmtcSessionSubs {
    fn drop(&mut self) {
        self.clear();
    }
}

fn media_watch_loop(shared: &Arc<(Mutex<MediaWatch>, Condvar)>, mut shown: MediaPlaybackState) {
    // SAFETY: COM MTA for this worker thread (WinRT and WIC); uninitialized on exit below.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let (lock, cv) = &**shared;
    let mgr_sub = media_manager().map(|mgr| SmtcManagerSub::subscribe(mgr, shared));
    let mut session_subs = SmtcSessionSubs::default();

    loop {
        let resubscribe = {
            let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if watch.stopped {
                    drop(watch);
                    drop(session_subs);
                    drop(mgr_sub);
                    if com_hr.is_ok() {
                        // SAFETY: Matches successful `CoInitializeEx` on this same thread.
                        unsafe { CoUninitialize() };
                    }
                    return;
                }
                if watch.dirty {
                    watch.dirty = false;
                    watch.settle_at = None;
                    break std::mem::take(&mut watch.sessions_dirty);
                }
                if let Some(deadline) = watch.settle_at {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        watch.settle_at = None;
                        break std::mem::take(&mut watch.sessions_dirty);
                    }
                    watch = cv
                        .wait_timeout(watch, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                } else {
                    // Park at 0.00% CPU until an SMTC event, `kick()`, or `Drop`.
                    watch = cv.wait(watch).unwrap_or_else(PoisonError::into_inner);
                }
            }
        };

        if let Some(sub) = &mgr_sub {
            if resubscribe {
                session_subs.refresh(&sub.mgr, shared);
            }
            let now = query_media_with(&sub.mgr);
            if now.active
                && let Some(wait) = media_cover_keeper().ask_again_in(Instant::now())
            {
                let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
                watch.settle_at.get_or_insert(Instant::now() + wait);
            }
            if now != shown {
                shown = now.clone();
                let mut watch = lock.lock().unwrap_or_else(PoisonError::into_inner);
                if watch.stopped {
                    break;
                }
                watch.latest = Some(now);
                if let Some(notify) = &watch.notify {
                    notify();
                }
            }
        }
    }

    drop(session_subs);
    drop(mgr_sub);
    if com_hr.is_ok() {
        // SAFETY: Matches successful `CoInitializeEx` on this same thread.
        unsafe { CoUninitialize() };
    }
}

/// Has what is shown play, or pause, whatever it does now. Of several in a row only the last
/// counts: told to turn around each time, a player misses one and ends up the wrong way.
pub(crate) fn set_media_playing(play: bool) {
    // The tests press Play too, and are not to stop what the person is listening to.
    if cfg!(test) {
        return;
    }
    static ASKED: AtomicU64 = AtomicU64::new(0);
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let mine = ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = std::thread::Builder::new().name("mako-media-play".to_string()).spawn(move || {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        if ASKED.load(Ordering::Acquire) != mine {
            return;
        }
        let Some(session) = media_manager().and_then(|mgr| media_session(&mgr)) else {
            return;
        };
        let asked = if play { session.TryPlayAsync() } else { session.TryPauseAsync() };
        let done = asked.ok().and_then(|asked| asked.join().ok()).unwrap_or(false);
        if !done && session_playing(&session) != play {
            send_key_combo(VK_MEDIA_PLAY_PAUSE.0, false, false, false, false);
        }
    });
}

pub fn send_media_command(cmd: MediaCommand) {
    // The tests press Play too, and are not to stop what the person is listening to.
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("mako-media-cmd".to_string())
        .spawn(move || {
            let handled = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .ok()
                .and_then(|op| op.join().ok())
                // The one that is shown, which need not be Windows' current one.
                .and_then(|mgr| media_session(&mgr))
                .and_then(|session| {
                    let op = match cmd {
                        MediaCommand::PlayPause => session.TryTogglePlayPauseAsync().ok()?,
                        MediaCommand::Next => session.TrySkipNextAsync().ok()?,
                        MediaCommand::Previous => session.TrySkipPreviousAsync().ok()?,
                    };
                    op.join().ok()
                })
                .unwrap_or(false);

            if !handled {
                let vk = match cmd {
                    MediaCommand::PlayPause => VK_MEDIA_PLAY_PAUSE.0,
                    MediaCommand::Next => VK_MEDIA_NEXT_TRACK.0,
                    MediaCommand::Previous => VK_MEDIA_PREV_TRACK.0,
                };
                send_key_combo(vk, false, false, false, false);
            }
        });
}

/// Collects a full live snapshot for the Control Center panel.
pub fn query_control_center_state(hmon_raw: isize, lang: Language) -> ControlCenterState {
    let s = ui_strings(lang);
    let net = query_network_status(false);
    let wifi_label = match &net.kind {
        NetworkKind::Wifi { ssid, .. } if !ssid.is_empty() => ssid.clone(),
        NetworkKind::Ethernet => s.ethernet_connected.to_string(),
        _ if net.wifi_enabled => s.on_label.to_string(),
        _ => s.off_label.to_string(),
    };
    let (bt_avail, bt_on) = query_bluetooth_state();
    let dnd = query_dnd_enabled();
    let brightness = query_monitor_brightness(hmon_raw);
    let (volume, muted, audio_devices) = query_audio_state();
    let media = query_media_playback();
    let bluetooth_devices = if bt_avail {
        query_bluetooth_devices()
    } else {
        Vec::new()
    };
    let nearby_sharing = devices::nearby_sharing_with(bt_avail);

    ControlCenterState {
        wifi_enabled: net.wifi_enabled || matches!(net.kind, NetworkKind::Wifi { .. }),
        wifi_label,
        wifi_supported: net.wifi_supported,
        ethernet_connected: matches!(net.kind, NetworkKind::Ethernet),
        bluetooth_available: bt_avail,
        bluetooth_enabled: bt_on,
        dnd_enabled: dnd,
        brightness,
        volume,
        muted,
        audio_devices,
        media,
        bluetooth_devices,
        nearby_sharing,
    }
}

// ---------------------------------------------------------------------------
// Active App Resolution, Window Probing & Management
// ---------------------------------------------------------------------------

/// Per-monitor window geometry probe for contextual frost. Full screen is the Dock's own rule
/// (`dock_edge::full_screen_window`), asked by each bar for its display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MonitorWindowContext {
    pub top_window_touching: bool,
    pub has_focused_window: bool,
}

/// The window classes of the desktop (Windows' own and Mako's) and of the taskbars, which are
/// no app's window.
const DESKTOP_SHELL_CLASSES: [&str; 8] = [
    "Progman",
    "WorkerW",
    "MakoDesktopWindow",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "EdgeUiInputTopWndClass",
    "ApplicationManager_ImmersiveShellWindow",
];

/// Whether `class` (a window class name, UTF-16) is one of `DESKTOP_SHELL_CLASSES`. Compared
/// as it stands: no `String` is made for each window looked at.
fn is_desktop_shell_class(class: &[u16]) -> bool {
    DESKTOP_SHELL_CLASSES.iter().any(|name| {
        name.len() == class.len() && name.bytes().map(u16::from).eq(class.iter().copied())
    })
}

pub fn probe_monitors_window_context(
    monitors: &[MonitorEntry],
    bar_height_dip: f32,
    shell_pid: u32,
) -> Vec<MonitorWindowContext> {
    let mut out = vec![MonitorWindowContext::default(); monitors.len()];
    // SAFETY: Read-only query of foreground HWND.
    let fg = unsafe { GetForegroundWindow() };

    struct ProbeCtx<'a> {
        monitors: &'a [MonitorEntry],
        bar_height_dip: f32,
        shell_pid: u32,
        fg: HWND,
        out: &'a mut [MonitorWindowContext],
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut ProbeCtx<'_>) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == ctx.shell_pid {
            return BOOL(1);
        }

        // Fast geometry rejection BEFORE class-name queries and expensive DWM ALPC calls.
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w < 120 || h < 80 {
            return BOOL(1);
        }

        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let Some(idx) = ctx
            .monitors
            .iter()
            .position(|m| m.hmon_raw == hmon.0 as isize)
        else {
            return BOOL(1);
        };
        let mon = ctx.monitors[idx];
        let sr = mon.metrics.screen_rect;
        let bar_h = (ctx.bar_height_dip * mon.metrics.dpi_scale).round() as i32;
        let is_fg = hwnd == ctx.fg;

        // Top-touching check: maximized window or window whose top touches near/under the top bar.
        let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
        let top_touches = rc.top <= sr.y + bar_h + 10 && rc.bottom > sr.y + bar_h + 40;
        let candidate_top_touch = (zoomed || top_touches) && w >= sr.width / 4;

        // Non-foreground windows can only set `top_window_touching`; skip class + DWM ALPC when
        // this window cannot change that bit.
        if !is_fg && (ctx.out[idx].top_window_touching || !candidate_top_touch) {
            return BOOL(1);
        }

        // Ignore Windows desktop shells & taskbars (zero-allocation UTF-16 comparison).
        let mut cls_buf = [0u16; 64];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) }.max(0) as usize;
        if is_desktop_shell_class(&cls_buf[..cls_len.min(cls_buf.len())]) {
            return BOOL(1);
        }

        // Ignore cloaked UWP/virtual-desktop windows (deferred until last to minimize DWM ALPC).
        let mut cloaked = 0u32;
        if unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
        }
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        if is_fg {
            ctx.out[idx].has_focused_window = true;
        }

        if candidate_top_touch {
            ctx.out[idx].top_window_touching = true;
        }

        BOOL(1)
    }

    let mut ctx = ProbeCtx {
        monitors,
        bar_height_dip,
        shell_pid,
        fg,
        out: &mut out,
    };
    let _ = unsafe {
        EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut ProbeCtx<'_>) as isize),
        )
    };
    out
}

/// Whether the desktop itself is what has the focus.
fn desktop_is_focused() -> bool {
    // SAFETY: Read-only queries of the foreground window, into a stack buffer.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(fg, &mut class).max(0) as usize;
        matches!(
            String::from_utf16_lossy(&class[..len]).as_str(),
            "Progman" | "WorkerW" | "MakoDesktopWindow"
        )
    }
}

/// The window in front for each bar, told from the windows open on its display, front to back:
/// the one with the focus, else the one that had it there last (the focus is on another display
/// or on Mako's own menus), else the frontmost regular (non-topmost) window, else the frontmost
/// window. `None` where the display shows the desktop.
fn front_windows(
    open: &[(WindowId, bool, bool, usize)],
    desktop: Option<usize>,
    last: &[Option<WindowId>],
) -> Vec<Option<WindowId>> {
    last.iter()
        .enumerate()
        .map(|(bar, last)| {
            if desktop == Some(bar) {
                return None;
            }
            let here = || open.iter().filter(move |(_, _, _, on)| *on == bar);
            here()
                .find(|(_, focused, _, _)| *focused)
                .or_else(|| here().find(|(id, _, _, _)| Some(*id) == *last))
                .or_else(|| here().find(|(_, _, topmost, _)| !*topmost))
                .or_else(|| here().next())
                .map(|(id, _, _, _)| *id)
        })
        .collect()
}

/// The bar a display's windows belong to: its own, or the primary one for a display without.
fn bar_of_display(monitors: &[MonitorEntry], hmon_raw: isize) -> usize {
    monitors
        .iter()
        .position(|monitor| monitor.hmon_raw == hmon_raw)
        .or_else(|| monitors.iter().position(|monitor| monitor.is_primary))
        .unwrap_or(0)
}

/// The app each menu bar shows: the one in front on its own display. `monitors` are the bars'
/// displays, `last` the window each showed last, and `desktop_on` the display the desktop got
/// the focus on (`None` while it does not have it).
pub fn resolve_active_apps(
    windows: &[WindowInfo],
    monitors: &[MonitorEntry],
    last: &[Option<WindowId>],
    desktop_on: &mut Option<isize>,
    shell_pid: u32,
) -> Vec<(Option<WindowId>, ActiveAppInfo)> {
    let eligible: Vec<&WindowInfo> = windows
        .iter()
        .filter(|w| should_show_in_dock(w, shell_pid))
        .collect();
    // SAFETY: Plain lookups; a window that is gone gives the nearest display.
    let display_of = |id: WindowId| unsafe {
        MonitorFromWindow(HWND(id.0 as usize as *mut c_void), MONITOR_DEFAULTTONEAREST).0 as isize
    };
    let open: Vec<(WindowId, bool, bool, usize)> = eligible
        .iter()
        .filter(|w| !w.is_minimized)
        .map(|w| {
            (
                w.id,
                w.is_focused,
                w.is_topmost,
                bar_of_display(monitors, display_of(w.id)),
            )
        })
        .collect();
    if desktop_is_focused() {
        // The desktop is one window across the displays: the one it was clicked on tells.
        if desktop_on.is_none() {
            let pointed = crate::dpi::pointer_monitor(monitors);
            *desktop_on = Some(pointed.map_or(0, |monitor| monitor.hmon_raw));
        }
    } else {
        *desktop_on = None;
    }
    let desktop = desktop_on.map(|hmon| bar_of_display(monitors, hmon));
    front_windows(&open, desktop, last)
        .into_iter()
        .map(|front| {
            let info = front
                .and_then(|id| eligible.iter().find(|w| w.id == id))
                .map_or_else(
                    || build_finder_active_info(&eligible),
                    |win| build_active_info(win, &eligible),
                );
            (front, info)
        })
        .collect()
}

fn build_active_info(win: &WindowInfo, eligible: &[&WindowInfo]) -> ActiveAppInfo {
    let app_id = if !win.app_id.trim().is_empty() {
        win.app_id.to_ascii_lowercase()
    } else {
        normalize_app_id(&win.exe_path, &win.title)
    };
    let is_finder = app_id.eq_ignore_ascii_case("mako-finder");
    let display_name = if is_finder {
        "Finder".to_string()
    } else {
        display_name_from_exe(&win.exe_path, &win.title)
    };

    let app_windows: Vec<ActiveAppWindow> = eligible
        .iter()
        .filter(|w| {
            let id = if !w.app_id.trim().is_empty() {
                w.app_id.to_ascii_lowercase()
            } else {
                normalize_app_id(&w.exe_path, &w.title)
            };
            id == app_id
        })
        .map(|w| ActiveAppWindow {
            id: w.id,
            title: if w.title.trim().is_empty() {
                display_name.clone()
            } else {
                w.title.clone()
            },
            is_focused: w.id == win.id,
            is_minimized: w.is_minimized,
        })
        .collect();

    ActiveAppInfo {
        app_id,
        display_name,
        exe_path: win.exe_path.clone(),
        hwnd: Some(win.id),
        pid: win.pid,
        is_finder_or_desktop: is_finder,
        windows: app_windows,
    }
}

fn build_finder_active_info(eligible: &[&WindowInfo]) -> ActiveAppInfo {
    let finder_windows: Vec<ActiveAppWindow> = eligible
        .iter()
        .filter(|w| w.app_id.eq_ignore_ascii_case("mako-finder"))
        .map(|w| ActiveAppWindow {
            id: w.id,
            title: if w.title.trim().is_empty() {
                "Finder".to_string()
            } else {
                w.title.clone()
            },
            is_focused: w.is_focused,
            is_minimized: w.is_minimized,
        })
        .collect();
    let hwnd = finder_windows.first().map(|w| w.id);
    ActiveAppInfo {
        app_id: "mako-finder".to_string(),
        display_name: "Finder".to_string(),
        exe_path: "mako-finder.exe".to_string(),
        hwnd,
        pid: 0,
        is_finder_or_desktop: true,
        windows: finder_windows,
    }
}

fn hwnd_from_id(id: WindowId) -> Option<HWND> {
    if id.0 == 0 {
        return None;
    }
    let h = HWND(id.0 as usize as *mut c_void);
    if unsafe { IsWindow(Some(h)) }.as_bool() {
        Some(h)
    } else {
        None
    }
}

pub fn focus_window_id(id: WindowId) {
    bring_window_forward_now(id);
}

pub fn minimize_window_id(id: WindowId) {
    let _ = ask_window(id, Ask::Minimize);
}

pub fn toggle_maximize_window_id(id: WindowId) {
    if let Some(h) = hwnd_from_id(id) {
        let what = if unsafe { IsZoomed(h) }.as_bool() {
            Ask::Restore
        } else {
            Ask::Maximize
        };
        let _ = ask_window(id, what);
        let _ = unsafe { SetForegroundWindow(h) };
    }
}

pub fn hide_app_windows(ids: &[WindowId]) {
    for &id in ids {
        minimize_window_id(id);
    }
}

pub fn hide_other_apps(windows: &[WindowInfo], keep_app_id: &str, shell_pid: u32) {
    for w in windows {
        if !should_show_in_dock(w, shell_pid) || w.is_minimized {
            continue;
        }
        let id = if !w.app_id.trim().is_empty() {
            w.app_id.to_ascii_lowercase()
        } else {
            normalize_app_id(&w.exe_path, &w.title)
        };
        if !id.eq_ignore_ascii_case(keep_app_id) {
            minimize_window_id(w.id);
        }
    }
}

pub fn show_all_windows(windows: &[WindowInfo], shell_pid: u32) {
    for w in windows {
        if !should_show_in_dock(w, shell_pid) {
            continue;
        }
        if w.is_minimized {
            let _ = ask_window(w.id, Ask::Restore);
        }
    }
}

pub fn bring_app_windows_to_front(ids: &[WindowId]) {
    for &id in ids {
        focus_window_id(id);
    }
}

pub fn quit_app_windows(ids: &[WindowId]) {
    for &id in ids {
        let _ = ask_window(id, Ask::Close);
    }
}

pub fn force_terminate_pid(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    // SAFETY: User-initiated Force Quit on a selected application process.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }) else {
        return false;
    };
    let ok = unsafe { TerminateProcess(handle, 1) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    ok
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSnapMode {
    LeftHalf,
    RightHalf,
    Center,
}

pub fn snap_window_id(id: WindowId, mode: WindowSnapMode) {
    let Some(h) = hwnd_from_id(id) else {
        return;
    };
    let hmon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    let monitors = all_monitors_metrics();
    let wa = monitors
        .iter()
        .find(|m| m.hmon_raw == hmon.0 as isize)
        .or_else(|| monitors.first())
        .map(|m| m.metrics.work_area)
        .unwrap_or_else(|| ScreenRect::new(0, 28, 1920, 1052));

    if unsafe { IsZoomed(h) }.as_bool() || unsafe { IsIconic(h) }.as_bool() {
        let _ = ask_window(id, Ask::Restore);
    }

    let (x, y, w, hh) = match mode {
        WindowSnapMode::LeftHalf => (wa.x, wa.y, wa.width / 2, wa.height),
        WindowSnapMode::RightHalf => (wa.x + wa.width / 2, wa.y, wa.width - wa.width / 2, wa.height),
        WindowSnapMode::Center => {
            let cw = ((wa.width as f32) * 0.72).round() as i32;
            let ch = ((wa.height as f32) * 0.78).round() as i32;
            (wa.x + (wa.width - cw) / 2, wa.y + (wa.height - ch) / 2, cw, ch)
        }
    };
    let placed = unsafe {
        SetWindowPos(
            h,
            None,
            x,
            y,
            w.max(320),
            hh.max(240),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
    if let Err(err) = placed {
        // An app that runs as administrator: only it can move its windows.
        capture_log(&format!("window hwnd={:#x} {mode:?}: not moved: {err}", id.0));
    }
    let _ = unsafe { SetForegroundWindow(h) };
}

// ---------------------------------------------------------------------------
// Smooth Post-Drag Top-Bar Settle Animator (Option 2: zero interference during drag,
// silky 120 Hz cubic ease-out slide down to flush below the top menu bar on release)
// ---------------------------------------------------------------------------

const TOP_SETTLE_IGNORED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "MakoDesktopWindow",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "EdgeUiInputTopWndClass",
    "ApplicationManager_ImmersiveShellWindow",
    "ApplicationManager_DesktopShellWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "XamlExplorerHostIslandWindow",
    "#32768",
    "DropDown",
    "SysShadow",
    "tooltips_class32",
    "MSCTFIME UI",
    "IME",
];

#[derive(Clone, Copy, Debug)]
struct TopSettleWindowProps<'a> {
    pid: u32,
    shell_pid: u32,
    class_name: &'a str,
    style: u32,
    ex_style: u32,
    has_owner: bool,
    is_cloaked: bool,
    win_rect: ScreenRect,
    ext_rect: ScreenRect,
    screen_rect: ScreenRect,
    from_user_drag: bool,
}

fn is_top_settle_eligible(p: TopSettleWindowProps<'_>) -> bool {
    if p.pid == 0 || p.pid == p.shell_pid || p.is_cloaked {
        return false;
    }
    if (p.style & WS_CHILD.0) != 0 {
        return false;
    }
    if TOP_SETTLE_IGNORED_CLASSES
        .iter()
        .any(|cls| p.class_name.eq_ignore_ascii_case(cls))
    {
        return false;
    }
    if p.win_rect.width < 120 || p.win_rect.height < 80 {
        return false;
    }
    // Never touch fullscreen windows (games, fullscreen video, F11 browsers).
    let covers_screen = p.ext_rect.x <= p.screen_rect.x + 2
        && p.ext_rect.y <= p.screen_rect.y + 2
        && p.ext_rect.right() >= p.screen_rect.right() - 2
        && p.ext_rect.bottom() >= p.screen_rect.bottom() - 2;
    if covers_screen {
        return false;
    }
    if !p.from_user_drag {
        let lower_cls = p.class_name.to_ascii_lowercase();
        if lower_cls.contains("popup")
            || lower_cls.contains("tooltip")
            || lower_cls.contains("menu")
        {
            return false;
        }
        let is_app = (p.ex_style & WS_EX_APPWINDOW.0) != 0;
        let is_tool = (p.ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let is_no_activate = (p.ex_style & WS_EX_NOACTIVATE.0) != 0;
        let is_transparent = (p.ex_style & WS_EX_TRANSPARENT.0) != 0;
        let is_topmost = (p.ex_style & WS_EX_TOPMOST.0) != 0;
        if is_no_activate || is_transparent || (is_tool && !is_app) {
            return false;
        }
        let has_caption = (p.style & WS_CAPTION.0) == WS_CAPTION.0;
        let has_frame = (p.style & WS_THICKFRAME.0) != 0;
        // Leave captionless topmost overlays (Video PiP, HUDs, OSDs, floating widgets) untouched.
        if is_topmost && !has_caption {
            return false;
        }
        // Only reposition windows that have a draggable title bar (including owned captioned
        // dialogs like Open/Save) or unowned resizable custom-chrome app windows.
        if !has_caption && !(has_frame && !p.has_owner) {
            return false;
        }
    }
    true
}

/// Computes the outer `SetWindowPos` Y coordinate that places a window flush below `bar_rect`,
/// or `None` when the window is already clear of the top bar, off-monitor, or has its title bar
/// reachable on another monitor stacked above `screen_rect`.
fn compute_top_bar_settle_y(
    win_rect: ScreenRect,
    ext_rect: ScreenRect,
    screen_rect: ScreenRect,
    bar_rect: ScreenRect,
    all_monitors: &[ScreenRect],
) -> Option<i32> {
    let top_inset = (ext_rect.y - win_rect.y).clamp(0, 24);
    let visible_top = win_rect.y + top_inset;
    let visible_bottom = ext_rect.bottom();
    let visible_left = ext_rect.x;
    let visible_right = ext_rect.right();
    let bar_bottom = bar_rect.bottom();

    if visible_top >= bar_bottom {
        return None;
    }
    // Ignore completely off-screen / parked windows (e.g. Win32 `-32000, -32000` parking).
    if visible_bottom <= screen_rect.y
        || visible_right <= screen_rect.x
        || visible_left >= screen_rect.right()
    {
        return None;
    }
    // On vertically stacked monitors, if the title bar is actually reachable on a monitor above
    // `screen_rect`, do not pull the window down onto the lower monitor.
    if visible_top < screen_rect.y
        && all_monitors.iter().any(|mon| {
            *mon != screen_rect
                && visible_top >= mon.y
                && visible_top < mon.bottom()
                && visible_right > mon.x
                && visible_left < mon.right()
        })
    {
        return None;
    }

    let target_y = bar_bottom - top_inset;
    ((target_y - win_rect.y).abs() > 1).then_some(target_y)
}

fn rect_to_screen_rect(rc: RECT) -> ScreenRect {
    ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

const AUTO_SETTLE_COOLDOWN: Duration = Duration::from_secs(2);
const NEWLY_SHOWN_WATCH_TTL: Duration = Duration::from_millis(1500);
const MAX_WATCHED_NEWLY_SHOWN: usize = 16;

struct TopSettleAnim {
    hwnd: HWND,
    x: i32,
    start_y: i32,
    target_y: i32,
    last_applied_y: i32,
    started_at: Instant,
    duration_secs: f32,
    /// `true` after an interactive drag release (yields immediately if the user presses LMB again);
    /// `false` for automatic show/open settles so a click that opened a window does not abort it.
    cancel_on_lbutton: bool,
}

/// Smoothly glides normal top-level windows out from underneath the top menu bar after a user drag
/// release (`EVENT_SYSTEM_MOVESIZEEND`), when a window opens/restores under or above the top bar,
/// or when existing windows are swept on startup/display changes. Never interferes mid-drag and
/// settles cleanly to 0% CPU/GPU at idle.
#[derive(Default)]
pub struct WindowTopSettleAnimator {
    anims: Vec<TopSettleAnim>,
    dragging_hwnd: Option<isize>,
    recent_auto_settles: HashMap<isize, Instant>,
    newly_shown: Vec<(isize, Instant)>,
}

impl WindowTopSettleAnimator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_animating(&self) -> bool {
        !self.anims.is_empty()
    }

    pub fn has_pending_newly_shown(&self) -> bool {
        !self.newly_shown.is_empty()
    }

    /// Immediately cancels an in-flight settle if the user grabs/drags a window again, and marks
    /// `hwnd_raw` as actively dragged so automatic triggers do not interfere until release.
    pub fn cancel_for(&mut self, hwnd_raw: isize) {
        if hwnd_raw == 0 {
            self.anims.clear();
            self.dragging_hwnd = None;
            self.newly_shown.clear();
            return;
        }
        self.dragging_hwnd = Some(hwnd_raw);
        self.anims.retain(|anim| anim.hwnd.0 as isize != hwnd_raw);
        self.newly_shown.retain(|&(raw, _)| raw != hwnd_raw);
    }

    pub fn cancel_all(&mut self) {
        self.anims.clear();
        self.dragging_hwnd = None;
        self.newly_shown.clear();
    }

    fn prune_state(&mut self, now: Instant) {
        self.recent_auto_settles
            .retain(|_, at| now.saturating_duration_since(*at) < AUTO_SETTLE_COOLDOWN);
        self.newly_shown
            .retain(|&(_, at)| now.saturating_duration_since(at) < NEWLY_SHOWN_WATCH_TTL);
    }

    fn is_auto_blocked(&self, hwnd_raw: isize, now: Instant) -> bool {
        self.dragging_hwnd == Some(hwnd_raw)
            || self.anims.iter().any(|a| a.hwnd.0 as isize == hwnd_raw)
            || self
                .recent_auto_settles
                .get(&hwnd_raw)
                .is_some_and(|at| now.saturating_duration_since(*at) < AUTO_SETTLE_COOLDOWN)
    }

    fn watch_newly_shown(&mut self, hwnd_raw: isize, now: Instant) {
        self.newly_shown.retain(|&(raw, _)| raw != hwnd_raw);
        if self.newly_shown.len() >= MAX_WATCHED_NEWLY_SHOWN {
            self.newly_shown.remove(0);
        }
        self.newly_shown.push((hwnd_raw, now));
    }

    /// Inspects a window right after `EVENT_SYSTEM_MOVESIZEEND`. If its visible top edge ended
    /// up tucked underneath a monitor's top menu bar (or above the monitor top edge with no
    /// display stacked above), starts a smooth ease-out slide down to `bar_rect.bottom()` and
    /// returns `true` so the caller wakes the VSync pacer.
    pub fn on_window_released(
        &mut self,
        hwnd_raw: isize,
        bars: &[(isize, ScreenRect, ScreenRect)],
        all_monitors: &[ScreenRect],
        shell_pid: u32,
    ) -> bool {
        if self.dragging_hwnd == Some(hwnd_raw) {
            self.dragging_hwnd = None;
        }
        self.newly_shown.retain(|&(raw, _)| raw != hwnd_raw);
        self.recent_auto_settles.remove(&hwnd_raw);
        self.anims.retain(|anim| anim.hwnd.0 as isize != hwnd_raw);
        self.try_start_settle(hwnd_raw, bars, all_monitors, shell_pid, true)
    }

    /// Inspects a window right after it shows, uncloaks, or restores from minimized.
    ///
    /// If it is already trapped under/above a top menu bar, starts settling it immediately.
    /// Otherwise watches it briefly (`NEWLY_SHOWN_WATCH_TTL`) so apps that show first and restore
    /// saved coordinates shortly after via `SetWindowPos` are caught by [`Self::recheck_newly_shown`].
    pub fn on_window_appeared(
        &mut self,
        hwnd_raw: isize,
        bars: &[(isize, ScreenRect, ScreenRect)],
        all_monitors: &[ScreenRect],
        shell_pid: u32,
    ) -> bool {
        if hwnd_raw == 0 || bars.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.prune_state(now);
        if self.is_auto_blocked(hwnd_raw, now) {
            return false;
        }
        if self.try_start_settle(hwnd_raw, bars, all_monitors, shell_pid, false) {
            self.recent_auto_settles.insert(hwnd_raw, now);
            self.newly_shown.retain(|&(raw, _)| raw != hwnd_raw);
            true
        } else {
            self.watch_newly_shown(hwnd_raw, now);
            false
        }
    }

    /// Re-checks recently shown windows when a programmatic move or window-list refresh arrives,
    /// catching apps (e.g. Electron/Chromium/Qt) that restore saved bounds shortly after showing.
    pub fn recheck_newly_shown(
        &mut self,
        bars: &[(isize, ScreenRect, ScreenRect)],
        all_monitors: &[ScreenRect],
        shell_pid: u32,
    ) -> bool {
        if self.newly_shown.is_empty() || bars.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.prune_state(now);
        let watched: Vec<isize> = self.newly_shown.iter().map(|&(raw, _)| raw).collect();
        let mut started_any = false;
        let mut settled_now = Vec::new();
        for hwnd_raw in watched {
            if self.is_auto_blocked(hwnd_raw, now) {
                continue;
            }
            if self.try_start_settle(hwnd_raw, bars, all_monitors, shell_pid, false) {
                self.recent_auto_settles.insert(hwnd_raw, now);
                settled_now.push(hwnd_raw);
                started_any = true;
            }
        }
        if !settled_now.is_empty() {
            self.newly_shown.retain(|&(raw, _)| !settled_now.contains(&raw));
        }
        started_any
    }

    /// Sweeps already-open windows (e.g. on Mako startup, enabling the top menu bar, or display
    /// layout changes) and glides any trapped windows below their monitor's top bar.
    pub fn settle_open_windows(
        &mut self,
        windows: &[WindowInfo],
        bars: &[(isize, ScreenRect, ScreenRect)],
        all_monitors: &[ScreenRect],
        shell_pid: u32,
    ) -> bool {
        if bars.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.prune_state(now);
        let mut started_any = false;
        for win in windows {
            if !win.is_visible || win.is_minimized || win.is_cloaked || win.pid == shell_pid {
                continue;
            }
            let hwnd_raw = win.id.0 as isize;
            if self.is_auto_blocked(hwnd_raw, now) {
                continue;
            }
            if self.try_start_settle(hwnd_raw, bars, all_monitors, shell_pid, false) {
                self.recent_auto_settles.insert(hwnd_raw, now);
                started_any = true;
            }
        }
        started_any
    }

    fn try_start_settle(
        &mut self,
        hwnd_raw: isize,
        bars: &[(isize, ScreenRect, ScreenRect)],
        all_monitors: &[ScreenRect],
        shell_pid: u32,
        from_user_drag: bool,
    ) -> bool {
        if hwnd_raw == 0 || bars.is_empty() {
            return false;
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        // SAFETY: Read-only Win32 window state queries on the candidate HWND.
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool()
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || IsZoomed(hwnd).as_bool()
            {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf).max(0) as usize;
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);

            let mut win_rc = RECT::default();
            if GetWindowRect(hwnd, &mut win_rc).is_err() {
                return false;
            }
            let win_rect = rect_to_screen_rect(win_rc);

            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let Some(&(_, screen_rect, bar_rect)) =
                bars.iter().find(|&&(hm, _, _)| hm == hmon.0 as isize)
            else {
                return false;
            };

            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let has_owner = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            let mut cloaked = 0u32;
            let is_cloaked = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0;

            // Use DWM extended frame bounds so invisible resize shadows never create a gap or clip.
            let mut ext_rc = win_rc;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut ext_rc as *mut RECT).cast::<c_void>(),
                std::mem::size_of::<RECT>() as u32,
            );
            let ext_rect = rect_to_screen_rect(ext_rc);

            if !is_top_settle_eligible(TopSettleWindowProps {
                pid,
                shell_pid,
                class_name: &cls,
                style,
                ex_style,
                has_owner,
                is_cloaked,
                win_rect,
                ext_rect,
                screen_rect,
                from_user_drag,
            }) {
                return false;
            }

            let Some(target_y) = compute_top_bar_settle_y(
                win_rect,
                ext_rect,
                screen_rect,
                bar_rect,
                all_monitors,
            ) else {
                return false;
            };
            let dist = (target_y - win_rect.y).abs();
            let duration_secs = (0.14 + (dist as f32 / 140.0).clamp(0.0, 0.08)).clamp(0.14, 0.22);
            self.anims.retain(|a| a.hwnd != hwnd);
            self.anims.push(TopSettleAnim {
                hwnd,
                x: win_rect.x,
                start_y: win_rect.y,
                target_y,
                last_applied_y: win_rect.y,
                started_at: Instant::now(),
                duration_secs,
                cancel_on_lbutton: from_user_drag,
            });
            true
        }
    }

    /// Advances all active settle glides by one VSync frame using non-blocking `SWP_ASYNCWINDOWPOS`.
    pub fn step(&mut self) -> bool {
        if self.anims.is_empty() {
            return false;
        }
        let lbutton_down = self.anims.iter().any(|a| a.cancel_on_lbutton)
            && unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } < 0;

        self.anims.retain_mut(|anim| {
            if anim.cancel_on_lbutton && lbutton_down {
                return false;
            }
            // SAFETY: Read-only Win32 liveness/state checks on the animating HWND.
            unsafe {
                if !IsWindow(Some(anim.hwnd)).as_bool()
                    || !IsWindowVisible(anim.hwnd).as_bool()
                    || IsIconic(anim.hwnd).as_bool()
                    || IsZoomed(anim.hwnd).as_bool()
                {
                    return false;
                }
            }

            let t =
                (anim.started_at.elapsed().as_secs_f32() / anim.duration_secs).clamp(0.0, 1.0);
            // Smooth cubic ease-out: snappy launch, gentle magnetic arrival right below the top bar.
            let inv = 1.0 - t;
            let ease = 1.0 - inv * inv * inv;
            let next_y =
                anim.start_y + ((anim.target_y - anim.start_y) as f32 * ease).round() as i32;

            if next_y != anim.last_applied_y {
                // SAFETY: Non-blocking `SWP_ASYNCWINDOWPOS` guarantees Mako can NEVER stall on a busy app.
                let _ = unsafe {
                    SetWindowPos(
                        anim.hwnd,
                        None,
                        anim.x,
                        next_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    )
                };
                anim.last_applied_y = next_y;
            }

            t < 1.0
        });

        !self.anims.is_empty()
    }
}

/// Restores focus to `target` (if any) and dispatches a reliable keyboard shortcut via `SendInput`.
pub fn send_shortcut_to_window(
    target: Option<WindowId>,
    vk: u16,
    ctrl: bool,
    shift: bool,
    alt: bool,
) {
    if let Some(id) = target {
        focus_window_id(id);
    }
    let _ = std::thread::Builder::new()
        .name("mako-shortcut".to_string())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(35));
            send_key_combo(vk, ctrl, shift, alt, false);
        });
}

pub fn trigger_windows_notification_center() {
    let _ = std::thread::Builder::new()
        .name("mako-notif-center".to_string())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(30));
            send_key_combo(VK_N.0, false, false, false, true);
        });
}

fn send_key_combo(vk: u16, ctrl: bool, shift: bool, alt: bool, win: bool) {
    let mk = |key: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(key),
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    };
    let mut seq = Vec::with_capacity(10);
    if win {
        seq.push(mk(VK_LWIN.0, false));
    }
    if ctrl {
        seq.push(mk(VK_CONTROL.0, false));
    }
    if shift {
        seq.push(mk(VK_SHIFT.0, false));
    }
    if alt {
        seq.push(mk(VK_MENU.0, false));
    }
    seq.push(mk(vk, false));
    seq.push(mk(vk, true));
    if alt {
        seq.push(mk(VK_MENU.0, true));
    }
    if shift {
        seq.push(mk(VK_SHIFT.0, true));
    }
    if ctrl {
        seq.push(mk(VK_CONTROL.0, true));
    }
    if win {
        seq.push(mk(VK_LWIN.0, true));
    }
    // SAFETY: Contiguous `INPUT` slice matching `size_of::<INPUT>()`.
    unsafe {
        let _ = SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
}

// ---------------------------------------------------------------------------
// Power Actions, Settings Launch & Clipboard
// ---------------------------------------------------------------------------

pub fn lock_workstation() {
    // SAFETY: Standard Win32 screen lock.
    let _ = unsafe { LockWorkStation() };
}

pub fn sleep_system() {
    // SAFETY: Requests standard S3/Modern Standby suspend (not hibernate, not forced).
    let _ = unsafe { SetSuspendState(0, 0, 0) };
}

pub fn restart_system() {
    let _ = Command::new("shutdown")
        .args(["/r", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn shutdown_system() {
    let _ = Command::new("shutdown")
        .args(["/s", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn sign_out() {
    let _ = Command::new("shutdown")
        .args(["/l"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn open_shell_target(target: &str) {
    if crate::elevation::is_elevated() {
        let target = target.to_owned();
        let _ = std::thread::Builder::new()
            .name("mako-open-target".into())
            .spawn(move || crate::elevation::open_as_user(&target, ""));
        return;
    }
    let wide = to_wide_null(target);
    // SAFETY: Standard `ShellExecuteW` open verb on user-requested URI, app, or file path.
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn copy_text_to_clipboard(text: &str) -> bool {
    let wide = to_wide_null(text);
    let byte_len = wide.len() * 2;
    // SAFETY: Standard Win32 clipboard sequence owning `HGLOBAL` until transferred to OS.
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem);
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), ptr.cast::<u8>(), byte_len);
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0)));
        } else {
            let _: HGLOBAL = hmem;
        }
        let _ = CloseClipboard();
    }
    true
}

// ---------------------------------------------------------------------------
// Spotlight Universal Search Index (Apps, User Folders, Recent Files)
// ---------------------------------------------------------------------------

/// `PKEY_AppUserModel_ID` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5`) for `FOLDERID_AppsFolder`.
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3),
    pid: 5,
};

fn localized_pinned_title(pin: &PinnedApp, lang: Language) -> String {
    let lower_exec = pin.exec.to_ascii_lowercase();
    if lower_exec.ends_with("mako-calendar.exe") {
        calendar_strings(lang).calendar.to_string()
    } else if lower_exec.ends_with("mako-notes.exe") {
        shell_core::i18n::notes_strings_in(lang).app_name.to_string()
    } else if lower_exec.ends_with("mako-activity.exe") {
        shell_core::activity_strings_in(lang).app_title.to_string()
    } else if lower_exec.ends_with("mako-media.exe") {
        shell_core::i18n::media_strings_in(lang).app_title.to_string()
    } else if lower_exec.ends_with("mako-settings.exe") {
        ui_strings(lang).search_settings_category.to_string()
    } else {
        pin.name.clone()
    }
}

fn normalized_app_title_key(title: &str) -> String {
    fold_latin_lower(title.trim())
}

pub fn build_spotlight_catalog(pinned: &[PinnedApp], lang: Language) -> Vec<SpotlightItem> {
    let s = ui_strings(lang);
    let mut items: Vec<SpotlightItem> = Vec::with_capacity(256);
    let mut seen_titles: HashSet<String> = HashSet::new();
    let mut seen_targets: HashSet<String> = HashSet::new();

    // 1. Pinned Dock apps first (fast & always relevant, with localized Mako companion names).
    for pin in pinned.iter().filter(|pin| !pin.is_launcher()) {
        let title = localized_pinned_title(pin, lang);
        let key = normalized_app_title_key(&title);
        let raw_key = normalized_app_title_key(&pin.name);
        let target_key = pin
            .exec
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&pin.exec)
            .to_ascii_lowercase();
        let inserted = seen_titles.insert(key);
        if raw_key != normalized_app_title_key(&title) {
            seen_titles.insert(raw_key);
        }
        seen_targets.insert(target_key);
        if inserted {
            items.push(SpotlightItem {
                kind: SpotlightItemKind::App,
                title,
                subtitle: s.search_apps.to_string(),
                target: pin.exec.clone(),
            });
        }
    }

    // Companion Mako Activity Monitor next to the running shell executable (if not already pinned).
    if let Some(exe) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("mako-activity.exe"))
        .filter(|exe| exe.is_file())
        && seen_targets.insert("mako-activity.exe".to_string())
    {
        let title = shell_core::activity_strings_in(lang).app_title.to_string();
        if seen_titles.insert(normalized_app_title_key(&title)) {
            items.push(SpotlightItem {
                kind: SpotlightItemKind::App,
                title,
                subtitle: s.search_apps.to_string(),
                target: exe.to_string_lossy().into_owned(),
            });
        }
    }

    // Companion Mako Media next to the running shell executable (if not already pinned).
    if let Some(exe) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("mako-media.exe"))
        .filter(|exe| exe.is_file())
        && seen_targets.insert("mako-media.exe".to_string())
    {
        let title = shell_core::i18n::media_strings_in(lang).app_title.to_string();
        if seen_titles.insert(normalized_app_title_key(&title)) {
            items.push(SpotlightItem {
                kind: SpotlightItemKind::App,
                title,
                subtitle: s.search_apps.to_string(),
                target: exe.to_string_lossy().into_owned(),
            });
        }
    }

    // 2. Known user folders (open directly in Mako Finder!).
    if let Ok(home) = std::env::var("USERPROFILE") {
        let home_path = PathBuf::from(&home);
        let folders = [
            (s.go_home, home_path.clone()),
            (s.go_desktop, home_path.join("Desktop")),
            (s.go_documents, home_path.join("Documents")),
            (s.go_downloads, home_path.join("Downloads")),
            (s.go_pictures, home_path.join("Pictures")),
            (s.go_music, home_path.join("Music")),
        ];
        for (label, path) in folders {
            if path.exists() {
                items.push(SpotlightItem {
                    kind: SpotlightItemKind::Folder,
                    title: label.to_string(),
                    subtitle: path.display().to_string(),
                    target: path.display().to_string(),
                });
            }
        }
    }

    // 3. Installed Start Menu applications (`.lnk` shortcuts, depth <= 3, capped at 260 entries).
    let mut start_roots = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        start_roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        start_roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    for root in start_roots {
        collect_shortcuts(&root, 0, &mut seen_titles, &mut items, s.search_apps, 260);
    }

    // 3b. Installed Windows 11 MSIX / UWP & system apps from `shell:AppsFolder` (Calculator,
    //     Paint, Notepad, Photos, Snipping Tool, Microsoft Store, Terminal, Settings, etc.).
    collect_apps_folder_entries(&mut seen_titles, &mut seen_targets, &mut items, s.search_apps, 460);

    // 3c. Guarantee Windows Calculator is always searchable even if AppsFolder was unavailable.
    let calc_key = normalized_app_title_key(s.search_calculator);
    if !seen_titles.contains(&calc_key) && !seen_titles.contains("calculator") {
        seen_titles.insert(calc_key);
        items.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: s.search_calculator.to_string(),
            subtitle: s.search_apps.to_string(),
            target: "calc.exe".to_string(),
        });
    }

    // 4. Recent files (`%APPDATA%\Microsoft\Windows\Recent`).
    if let Ok(ad) = std::env::var("APPDATA") {
        let recent_dir = PathBuf::from(ad).join(r"Microsoft\Windows\Recent");
        if let Ok(entries) = std::fs::read_dir(&recent_dir) {
            let mut recent_files: Vec<(std::time::SystemTime, String, PathBuf)> = Vec::new();
            // All of them: the folder lists them by name, and the newest are wanted.
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                    && let Some(stem) = path.file_stem().and_then(|n| n.to_str())
                {
                    let modified = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    recent_files.push((modified, stem.to_string(), path));
                }
            }
            recent_files.sort_by_key(|b| std::cmp::Reverse(b.0));
            let files = recent_files
                .into_iter()
                .filter(|(_, _, path)| leads_to_a_file(path));
            for (_, name, path) in files.take(36) {
                items.push(SpotlightItem {
                    kind: SpotlightItemKind::RecentFile,
                    title: name,
                    subtitle: s.search_recent.to_string(),
                    target: path.display().to_string(),
                });
            }
        }
    }

    items
}

/// Enumerates Windows' virtual `FOLDERID_AppsFolder` (`shell:AppsFolder`) to index modern
/// UWP/MSIX apps (Calculator, Paint, Photos, Store, etc.) with their localized display names.
fn collect_apps_folder_entries(
    seen_titles: &mut HashSet<String>,
    seen_targets: &mut HashSet<String>,
    out: &mut Vec<SpotlightItem>,
    subtitle: &str,
    max_total: usize,
) {
    if out.len() >= max_total {
        return;
    }
    // SAFETY: Standard read-only Shell Item enumeration of `FOLDERID_AppsFolder` on the background
    // worker thread (COM is already initialized via `CoInitializeEx`).
    let folder: IShellItem = match unsafe {
        SHGetKnownFolderItem(&FOLDERID_AppsFolder, KNOWN_FOLDER_FLAG(0), None)
    } {
        Ok(item) => item,
        Err(_) => return,
    };
    let enumerator: IEnumShellItems = match unsafe { folder.BindToHandler(None, &BHID_EnumItems) } {
        Ok(en) => en,
        Err(_) => return,
    };

    loop {
        if out.len() >= max_total {
            break;
        }
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: `batch` has capacity 1 and `fetched` receives the actual count (0 or 1).
        let hr = unsafe { enumerator.Next(&mut batch, Some(&mut fetched)) };
        if hr.is_err() || fetched == 0 {
            break;
        }
        let Some(item) = batch[0].take() else {
            break;
        };
        let Ok(item2) = item.cast::<IShellItem2>() else {
            continue;
        };
        // SAFETY: `GetDisplayName` returns a `CoTaskMem`-allocated `PWSTR` freed via `CoTaskMemFree`.
        let name = match unsafe { item2.GetDisplayName(SIGDN_NORMALDISPLAY) } {
            Ok(pwstr) => {
                let text = unsafe { pwstr.to_string() }.unwrap_or_default();
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast())) };
                text
            }
            Err(_) => continue,
        };
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = normalized_app_title_key(trimmed);
        if lower.contains("uninstall") || lower.contains("desinstalar") || lower.contains("readme") {
            continue;
        }
        // SAFETY: `GetString` returns a `CoTaskMem`-allocated AUMID `PWSTR`.
        let aumid = match unsafe { item2.GetString(&PKEY_APP_USER_MODEL_ID) } {
            Ok(pwstr) => {
                let text = unsafe { pwstr.to_string() }.unwrap_or_default();
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0.cast())) };
                text
            }
            Err(_) => continue,
        };
        let aumid_trimmed = aumid.trim();
        if aumid_trimmed.is_empty() {
            continue;
        }
        let target_key = aumid_trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(aumid_trimmed)
            .to_ascii_lowercase();
        // Listed already or not: its counts of use are kept under this id.
        crate::launcher::usage::app_is_named(aumid_trimmed, trimmed);
        if seen_targets.contains(&target_key) || !seen_titles.insert(lower) {
            spell_as_the_app(out, trimmed);
            continue;
        }
        seen_targets.insert(target_key);
        out.push(SpotlightItem {
            kind: SpotlightItemKind::App,
            title: trimmed.to_string(),
            subtitle: subtitle.to_string(),
            target: format!(r"shell:AppsFolder\{aumid_trimmed}"),
        });
    }
}

/// An app already in the list under the same name is written as the installed one writes it: a
/// shortcut made by hand may be called "Chatgpt".
fn spell_as_the_app(items: &mut [SpotlightItem], name: &str) {
    let key = normalized_app_title_key(name);
    let capitals = |text: &str| text.chars().filter(|letter| letter.is_uppercase()).count();
    let listed = items
        .iter_mut()
        .find(|item| item.kind == SpotlightItemKind::App && normalized_app_title_key(&item.title) == key);
    if let Some(item) = listed
        && capitals(name) > capitals(&item.title)
    {
        item.title = name.to_string();
    }
}

/// The name the shell shows `path` with; `None` when it has none (or COM is not there to ask).
fn shell_display_name(path: &Path) -> Option<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: A NUL-terminated path; the name returned is copied, then freed as it must be.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let text = name.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(name.0.cast()));
        text.filter(|text| !text.trim().is_empty())
    }
}

/// Whether the shortcut at `path` leads to a file or a folder. The Recent folder has others too:
/// links a program was opened with (`ms-gamingoverlay:`), which name no place on a disk.
fn leads_to_a_file(path: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 24];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut header));
    // `HasLinkInfo`, in the `LinkFlags` of the header ([MS-SHLLINK] 2.1.1).
    read.is_ok() && header[20] & 0x02 != 0
}

fn collect_shortcuts(
    dir: &Path,
    depth: u32,
    seen: &mut HashSet<String>,
    out: &mut Vec<SpotlightItem>,
    subtitle: &str,
    max_total: usize,
) {
    if depth > 3 || out.len() >= max_total {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= max_total {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts(&path, depth + 1, seen, out, subtitle, max_total);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(stem) = path.file_stem().and_then(|n| n.to_str())
        {
            let lower = normalized_app_title_key(stem);
            if lower.contains("uninstall") || lower.contains("desinstalar") || lower.contains("readme")
            {
                continue;
            }
            // Windows shows its own apps in the user's language ("File Explorer.lnk").
            let title = shell_display_name(&path).unwrap_or_else(|| stem.to_string());
            let shown = normalized_app_title_key(&title);
            if seen.contains(&lower) || seen.contains(&shown) {
                continue;
            }
            seen.insert(shown);
            seen.insert(lower);
            out.push(SpotlightItem {
                kind: SpotlightItemKind::App,
                title,
                subtitle: subtitle.to_string(),
                target: path.display().to_string(),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Non-Blocking MTA Background Worker for System Status & Spotlight Index
// ---------------------------------------------------------------------------

/// Custom message posted when the MTA background worker publishes a fresh system status snapshot.
pub const WM_APP_STATUS_READY: u32 = 0x8000 + 42;

/// Cached system status snapshot read instantaneously by the UI thread with zero blocking I/O.
#[derive(Debug, Clone)]
pub struct SystemStatusSnapshot {
    pub battery: BatteryStatus,
    pub network: NetworkStatus,
    pub control_center: ControlCenterState,
    pub spotlight_catalog: Arc<[SpotlightItem]>,
}

impl Default for SystemStatusSnapshot {
    fn default() -> Self {
        Self {
            battery: BatteryStatus::default(),
            network: NetworkStatus::default(),
            control_center: ControlCenterState::default(),
            spotlight_catalog: Arc::from([]),
        }
    }
}

struct WorkerJobs {
    stop: bool,
    refresh_basic: bool,
    refresh_network_scan: bool,
    refresh_control_center: Option<(isize, Language)>,
    refresh_spotlight: Option<(Vec<PinnedApp>, Language, Option<CatalogUpdates>)>,
}

type CatalogWake = Box<dyn Fn() + Send>;

/// The catalogue as of now, for a panel already open with the one known before: it comes when
/// the worker has read it, waking the panel.
#[derive(Clone, Default)]
pub struct CatalogUpdates(Arc<Mutex<CatalogSlot>>);

#[derive(Default)]
struct CatalogSlot {
    fresh: Option<Arc<[SpotlightItem]>>,
    wake: Option<CatalogWake>,
}

impl CatalogUpdates {
    /// Calls `wake`, on the worker's thread, once the catalogue is here.
    pub(crate) fn wake_by(&self, wake: impl Fn() + Send + 'static) {
        if let Ok(mut slot) = self.0.lock() {
            if slot.fresh.is_some() {
                wake();
            }
            slot.wake = Some(Box::new(wake));
        }
    }

    pub(crate) fn take(&self) -> Option<Arc<[SpotlightItem]>> {
        self.0.lock().ok()?.fresh.take()
    }

    pub(crate) fn put(&self, catalog: Arc<[SpotlightItem]>) {
        if let Ok(mut slot) = self.0.lock() {
            slot.fresh = Some(catalog);
            if let Some(wake) = &slot.wake {
                wake();
            }
        }
    }
}

struct WorkerShared {
    jobs: Mutex<WorkerJobs>,
    cv: Condvar,
    snapshot: Mutex<SystemStatusSnapshot>,
}

/// Dedicated MTA (`COINIT_MULTITHREADED`) background worker executing all WinRT `.join()`,
/// `powercfg`, WLAN scans, DDC/CI brightness reads, and Start Menu indexing off the UI thread.
///
/// Guarantees ZERO UI-thread freezes/deadlocks and 0.00% CPU when parked on `Condvar`.
pub struct SystemStatusWorker {
    shared: Arc<WorkerShared>,
    handle: Option<JoinHandle<()>>,
}

impl SystemStatusWorker {
    pub fn spawn(
        notify_hwnd: HWND,
        initial_hmon: isize,
        initial_lang: Language,
        initial_pinned: Vec<PinnedApp>,
    ) -> Self {
        let initial_battery = query_battery_status_fast(PowerMode::Balanced);
        let shared = Arc::new(WorkerShared {
            jobs: Mutex::new(WorkerJobs {
                stop: false,
                refresh_basic: true,
                refresh_network_scan: true,
                // Read once at the start: the panel shows what is known as it opens, and would come up
                // the first time with the volume at half and no network.
                refresh_control_center: Some((initial_hmon, initial_lang)),
                refresh_spotlight: Some((initial_pinned, initial_lang, None)),
            }),
            cv: Condvar::new(),
            snapshot: Mutex::new(SystemStatusSnapshot {
                battery: initial_battery,
                ..Default::default()
            }),
        });

        let bg = Arc::clone(&shared);
        let hwnd_raw = notify_hwnd.0 as isize;
        let handle = std::thread::Builder::new()
            .name("mako-sys-status".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                // This worker is in the Multi-Threaded Apartment so WinRT `IAsyncOperation::join()`
                // NEVER deadlocks with the UI thread's STA message pump.
                let _com = ScopedComGuard::init();
                loop {
                    let (do_basic, do_net_scan, do_cc, do_spot) = {
                        let Ok(mut guard) = bg.jobs.lock() else {
                            break;
                        };
                        while !guard.stop
                            && !guard.refresh_basic
                            && !guard.refresh_network_scan
                            && guard.refresh_control_center.is_none()
                            && guard.refresh_spotlight.is_none()
                        {
                            guard = match bg.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.stop {
                            break;
                        }
                        let basic = std::mem::take(&mut guard.refresh_basic);
                        let net_scan = std::mem::take(&mut guard.refresh_network_scan);
                        let cc = guard.refresh_control_center.take();
                        let spot = guard.refresh_spotlight.take();
                        (basic, net_scan, cc, spot)
                    };

                    let mut bar_changed = false;
                    if do_basic || do_net_scan {
                        let bat = do_basic.then(query_battery_status);
                        let net = query_network_status(do_net_scan);
                        if let Ok(mut snap) = bg.snapshot.lock() {
                            if let Some(bat) = bat {
                                if snap.battery != bat {
                                    bar_changed = true;
                                }
                                snap.battery = bat;
                            }
                            if snap.network.kind != net.kind {
                                bar_changed = true;
                            }
                            snap.network = net;
                        }
                    }

                    if let Some((hmon_raw, lang)) = do_cc {
                        let cc = query_control_center_state(hmon_raw, lang);
                        if let Ok(mut snap) = bg.snapshot.lock() {
                            snap.control_center = cc;
                        }
                    }

                    if let Some((pinned, lang, updates)) = do_spot {
                        let catalog: Arc<[SpotlightItem]> =
                            Arc::from(build_spotlight_catalog(&pinned, lang));
                        if let Ok(mut snap) = bg.snapshot.lock() {
                            snap.spotlight_catalog = Arc::clone(&catalog);
                        }
                        if let Some(updates) = updates {
                            updates.put(catalog);
                        }
                    }

                    if bar_changed && hwnd_raw != 0 {
                        let h = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Thread-safe async notification to UI thread.
                        let _ = unsafe { PostMessageW(Some(h), WM_APP_STATUS_READY, WPARAM(0), LPARAM(0)) };
                    }
                }
            })
            .ok();

        Self { shared, handle }
    }

    pub fn snapshot(&self) -> SystemStatusSnapshot {
        self.shared
            .snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// The battery and the network alone, as `snapshot` has them: what the top bar shows. A
    /// whole snapshot copies Spotlight's catalogue and the album cover with it.
    pub fn battery_and_network(&self) -> (BatteryStatus, NetworkStatus) {
        self.shared
            .snapshot
            .lock()
            .map(|g| (g.battery, g.network.clone()))
            .unwrap_or_default()
    }

    /// O(1) ref-counted handle to Spotlight's cached catalogue alone.
    pub fn spotlight_catalog(&self) -> Arc<[SpotlightItem]> {
        self.shared
            .snapshot
            .lock()
            .map(|g| Arc::clone(&g.spotlight_catalog))
            .unwrap_or_else(|_| Arc::from([]))
    }

    /// Clones only the cached Control Center state (only needed when opening Control Center).
    pub fn control_center(&self) -> ControlCenterState {
        self.shared
            .snapshot
            .lock()
            .map(|g| g.control_center.clone())
            .unwrap_or_default()
    }

    pub fn request_basic_refresh(&self) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.refresh_basic = true;
            self.shared.cv.notify_one();
        }
    }

    pub fn request_network_scan(&self) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.refresh_network_scan = true;
            self.shared.cv.notify_one();
        }
    }

    pub fn request_control_center_refresh(&self, hmon_raw: isize, lang: Language) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.refresh_control_center = Some((hmon_raw, lang));
            self.shared.cv.notify_one();
        }
    }

    pub fn request_spotlight_refresh(&self, pinned: Vec<PinnedApp>, lang: Language) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.refresh_spotlight = Some((pinned, lang, None));
            self.shared.cv.notify_one();
        }
    }

    /// The same, handed to the panel that opens meanwhile as well.
    pub fn refresh_spotlight_into(
        &self,
        pinned: Vec<PinnedApp>,
        lang: Language,
        updates: &CatalogUpdates,
    ) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.refresh_spotlight = Some((pinned, lang, Some(updates.clone())));
            self.shared.cv.notify_one();
        }
    }
}

impl Drop for SystemStatusWorker {
    fn drop(&mut self) {
        if let Ok(mut j) = self.shared.jobs.lock() {
            j.stop = true;
            self.shared.cv.notify_all();
        }
        // Detach without blocking exit if an OS call is mid-flight.
        let _ = self.handle.take();
    }
}

#[cfg(test)]
mod context_probe_tests {
    use super::*;

    #[test]
    fn recent_links_to_no_file_are_left_out() {
        let dir = std::env::temp_dir().join(format!("mako-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = |name: &str, flags: u8, len: usize| {
            let mut data = vec![0u8; len];
            data[20] = flags;
            let path = dir.join(name);
            std::fs::write(&path, data).unwrap();
            path
        };
        // The flags Windows writes for a picture and for `ms-gamingoverlay:`.
        assert!(leads_to_a_file(&link("photo.png.lnk", 0x9B, 76)));
        assert!(!leads_to_a_file(&link("ms-gamingoverlay---.lnk", 0x81, 76)));
        assert!(!leads_to_a_file(&link("cut short.lnk", 0x9B, 22)));
        assert!(!leads_to_a_file(&dir.join("not there.lnk")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn desktop_shell_classes_match_utf16_without_allocating() {
        for name in DESKTOP_SHELL_CLASSES {
            let wide: Vec<u16> = name.encode_utf16().collect();
            assert!(
                is_desktop_shell_class(&wide),
                "expected {name} to be ignored"
            );
        }
        for app in ["Chrome_WidgetWin_1", "Notepad", "Progman2", "progman", ""] {
            let wide: Vec<u16> = app.encode_utf16().collect();
            assert!(
                !is_desktop_shell_class(&wide),
                "expected {app:?} not to be ignored"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_is_as_it_was_on_a_thread_that_asked_for_the_sound_or_a_picture() {
        std::thread::spawn(|| {
            let _ = query_audio_state();
            let _ = decode_picture(&[]);
            // SAFETY: Ended below, on this same thread.
            let other_kind = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert_eq!(other_kind, windows::Win32::Foundation::S_OK, "nothing was left begun");
            // SAFETY: As above.
            unsafe { CoUninitialize() };
        })
        .join()
        .expect("the thread went well");
    }

    #[test]
    fn each_bar_follows_the_window_in_front_on_its_own_display() {
        let [claude, editor, browser] = [1, 2, 3].map(WindowId);
        // Claude and the editor on display 0, the browser on display 1.
        let open = [
            (claude, true, false, 0),
            (browser, false, false, 1),
            (editor, false, false, 0),
        ];
        let last = front_windows(&open, None, &[None, None]);
        assert_eq!(last, [Some(claude), Some(browser)]);

        // Claude minimized: Windows gives the focus to the browser, on the other display.
        let open = [(browser, true, false, 1), (editor, false, false, 0)];
        assert_eq!(front_windows(&open, None, &last), [Some(editor), Some(browser)]);

        // Nothing else open there: its bar is the desktop's, and the other keeps its own app.
        let open = [(browser, true, false, 1)];
        assert_eq!(front_windows(&open, None, &last), [None, Some(browser)]);
    }

    #[test]
    fn a_bar_keeps_its_app_while_the_focus_is_elsewhere() {
        let [video, editor, browser] = [1, 2, 3].map(WindowId);
        // A window always on top is frontmost, but the editor is the one last used there.
        let open = [
            (video, false, true, 0),
            (browser, true, false, 1),
            (editor, false, false, 0),
        ];
        let last = [Some(editor), None];
        assert_eq!(front_windows(&open, None, &last), [Some(editor), Some(browser)]);
        // Even with no prior active window on display 0, an unfocused topmost overlay yields to
        // the regular window behind it.
        assert_eq!(
            front_windows(&open, None, &[None, None]),
            [Some(editor), Some(browser)]
        );
        // The focus on one of Mako's menus changes neither.
        let open = open.map(|(id, _, topmost, bar)| (id, false, topmost, bar));
        let last = [Some(editor), Some(browser)];
        assert_eq!(front_windows(&open, None, &last), last);
        // The desktop clicked on one display is that display's alone.
        assert_eq!(front_windows(&open, Some(1), &last), [Some(editor), None]);
    }

    #[test]
    fn a_display_without_a_bar_is_followed_by_the_primary_one() {
        let monitor = |hmon_raw, is_primary| MonitorEntry {
            metrics: Default::default(),
            is_primary,
            hmon_raw,
        };
        let both = [monitor(7, false), monitor(5, true)];
        assert_eq!([7, 5, 9].map(|hmon| bar_of_display(&both, hmon)), [0, 1, 1]);
        assert_eq!([7, 5].map(|hmon| bar_of_display(&both[1..], hmon)), [0, 0]);
    }

    #[test]
    fn top_bar_settle_y_handles_under_bar_far_above_top_offscreen_and_stacked_monitors() {
        let primary = ScreenRect::new(0, 0, 1920, 1080);
        let bar = ScreenRect::new(0, 0, 1920, 28);
        let side_monitor = ScreenRect::new(1920, 0, 1920, 1080);
        let upper_monitor = ScreenRect::new(0, -1080, 1920, 1080);

        // Already below top bar: untouched.
        let ok = ScreenRect::new(100, 40, 800, 600);
        assert_eq!(compute_top_bar_settle_y(ok, ok, primary, bar, &[primary]), None);

        // Flush at y=0 (tucked behind bar) with 4px DWM top shadow inset -> moves to 28 - 4 = 24.
        let outer = ScreenRect::new(100, -4, 800, 604);
        let ext = ScreenRect::new(100, 0, 800, 600);
        assert_eq!(
            compute_top_bar_settle_y(outer, ext, primary, bar, &[primary]),
            Some(24)
        );

        // Opened far above monitor top edge (previously skipped by the -64px cutoff): pulled down.
        let far_up = ScreenRect::new(200, -180, 900, 700);
        assert_eq!(
            compute_top_bar_settle_y(far_up, far_up, primary, bar, &[primary, side_monitor]),
            Some(28)
        );

        // Completely parked off-screen at (-32000, -32000): ignored.
        let parked = ScreenRect::new(-32000, -32000, 800, 600);
        assert_eq!(
            compute_top_bar_settle_y(parked, parked, primary, bar, &[primary]),
            None
        );

        // Vertically stacked monitors: title bar sitting on upper monitor is NOT yanked down.
        let straddling = ScreenRect::new(200, -180, 900, 700);
        assert_eq!(
            compute_top_bar_settle_y(
                straddling,
                straddling,
                primary,
                bar,
                &[primary, upper_monitor]
            ),
            None
        );

        // Vertically stacked monitors: window tucked under lower bar (y=8) IS settled.
        let under_lower = ScreenRect::new(200, 8, 900, 700);
        assert_eq!(
            compute_top_bar_settle_y(
                under_lower,
                under_lower,
                primary,
                bar,
                &[primary, upper_monitor]
            ),
            Some(28)
        );
    }

    #[test]
    fn top_bar_settle_eligibility_allows_app_windows_and_skips_overlays_and_fullscreen() {
        let screen = ScreenRect::new(0, 0, 1920, 1080);
        let normal_rect = ScreenRect::new(100, 0, 900, 650);
        let base = TopSettleWindowProps {
            pid: 4242,
            shell_pid: 999,
            class_name: "Chrome_WidgetWin_1",
            style: WS_CAPTION.0 | WS_THICKFRAME.0,
            ex_style: 0,
            has_owner: false,
            is_cloaked: false,
            win_rect: normal_rect,
            ext_rect: normal_rect,
            screen_rect: screen,
            from_user_drag: false,
        };
        assert!(is_top_settle_eligible(base));
        // Owned captioned dialog (Open/Save/Settings) is eligible.
        assert!(is_top_settle_eligible(TopSettleWindowProps {
            class_name: "#32770",
            has_owner: true,
            ..base
        }));
        // Borderless unowned resizable app window is eligible.
        assert!(is_top_settle_eligible(TopSettleWindowProps {
            style: WS_THICKFRAME.0,
            ..base
        }));
        // Fullscreen game or F11 browser (even with caption/frame) is never touched.
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            win_rect: screen,
            ext_rect: screen,
            ..base
        }));
        // Splash screen / captionless unresizable popup is skipped.
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            style: 0,
            ..base
        }));
        // Tool windows, no-activate popups, click-through overlays, and captionless topmost PiP are skipped.
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            ex_style: WS_EX_TOOLWINDOW.0,
            ..base
        }));
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            ex_style: WS_EX_NOACTIVATE.0,
            ..base
        }));
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            ex_style: WS_EX_TRANSPARENT.0,
            ..base
        }));
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            style: WS_THICKFRAME.0,
            ex_style: WS_EX_TOPMOST.0,
            ..base
        }));
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            class_name: "Xaml_WindowedPopupClass",
            ..base
        }));
        assert!(!is_top_settle_eligible(TopSettleWindowProps {
            is_cloaked: true,
            ..base
        }));
    }

    #[test]
    fn top_settle_animator_tracks_drag_guard_cooldown_and_newly_shown_watch_ttl() {
        let mut anim = WindowTopSettleAnimator::new();
        let now = Instant::now();

        // Watching newly shown windows deduplicates and caps the queue.
        for raw in 1..=20 {
            anim.watch_newly_shown(raw, now);
        }
        assert!(anim.has_pending_newly_shown());
        assert_eq!(anim.newly_shown.len(), MAX_WATCHED_NEWLY_SHOWN);
        assert_eq!(anim.newly_shown.last().map(|&(r, _)| r), Some(20));

        // Starting a drag on hwnd 20 blocks auto-settle and removes it from newly_shown.
        anim.cancel_for(20);
        assert!(anim.is_auto_blocked(20, now));
        assert!(!anim.newly_shown.iter().any(|&(r, _)| r == 20));

        // Cooldown blocks repeated auto-settles until expired.
        anim.recent_auto_settles.insert(99, now);
        assert!(anim.is_auto_blocked(99, now));
        assert!(!anim.is_auto_blocked(99, now + AUTO_SETTLE_COOLDOWN));

        // Pruning drops expired watch entries and cooldowns cleanly (0% idle cost).
        anim.prune_state(now + AUTO_SETTLE_COOLDOWN);
        assert!(!anim.has_pending_newly_shown());
        assert!(anim.recent_auto_settles.is_empty());
        assert!(!anim.is_animating());
    }
}
