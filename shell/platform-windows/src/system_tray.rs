//! Non-invasive Windows 11/10 System Tray discovery, live `Shell_TrayWnd` proxy, and interaction.
//!
//! Architecture & constraints:
//! - **Zero DLL injection** and **zero `ReadProcessMemory`** into `explorer.exe` or third-party apps.
//! - **Primary Engine (Real-Time `WM_COPYDATA` Proxy):** registers a hidden, zero-size, non-activating
//!   `Shell_TrayWnd` proxy window on a dedicated message thread (`mako-tray-host`) that intercepts
//!   `Shell_NotifyIcon` (`WM_COPYDATA`, `dwData == 1`, `dwSignature == 0x34753423`), forwards every
//!   packet straight through to Explorer's real `Shell_TrayWnd` so Windows stays 100% in sync,
//!   captures every app's live `HICON`, tooltip, callback message, and `uVersion`, and delivers real
//!   native left-click (`NIN_SELECT` / `WM_LBUTTONUP`) and right-click (`WM_CONTEXTMENU` /
//!   `WM_RBUTTONUP`) callbacks at the cursor position — even while Windows' taskbar is hidden!
//! - **Secondary Engine (Win11 XAML Bridge UIA Supplement):** also inspects
//!   `Windows.UI.Composition.DesktopWindowContentBridge` children of Explorer's `Shell_TrayWnd` and
//!   `TopLevelWindowForOverflowXamlIsland` + `NotifyIconOverflowWindow` to catch any modern packaged
//!   app that ignores `TaskbarCreated` broadcasts.
//! - **0.00% CPU & 0.00% GPU at idle:** the proxy thread blocks on `GetMessageW`; zero periodic
//!   polling timers.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_core::{
    IconBitmap, TrayIconEntry, display_name_from_exe, is_builtin_windows_tray_exe,
    is_builtin_windows_tray_item, normalize_tray_pin_key, sanitize_tray_tooltip,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_ITEMS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationElement3,
    IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_InvokePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_APPS,
    VK_B, VK_LWIN, VK_SPACE,
};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetCursorPos, GetMessageW, GetWindowThreadProcessId, HICON, HWND_BROADCAST,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SMTO_NORMAL, SW_RESTORE, SW_SHOW,
    SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SendNotifyMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage,
    UnregisterClassW, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, BSTR, GUID, PCWSTR, PWSTR, w};
use windows::Win32::System::Variant::VARIANT;

use crate::icons::{extract_tray_icon_bitmap, hicon_to_bitmap};
use crate::taskbar::explorer_tray_window;
use crate::tracker::to_wide_null;

/// Custom window message posted to the Dock HWND when the tray list updates.
pub const WM_APP_TRAY_READY: u32 = 0x8000 + 47;

const NOTIFY_ICON_SETTINGS_SUBKEY: PCWSTR = w!(r"Control Panel\NotifyIconSettings");
const MAX_TRAY_ICON_CACHE: usize = 64;
const TRAY_ICON_BITMAP_PX: u32 = 40;
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(600);

// Shell_NotifyIcon WM_COPYDATA protocol constants.
const SHELL_TRAY_COPYDATA_NOTIFY: usize = 1;
const SHELL_TRAY_SIGNATURE: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;
const NIF_STATE: u32 = 0x0000_0008;
const NIF_GUID: u32 = 0x0000_0020;
const NIS_HIDDEN: u32 = 0x0000_0001;
const NOTIFYICON_VERSION_4: u32 = 4;
const NIN_SELECT: u32 = 0x0400;

/// Prefix embedded in `TrayIconEntry::uia_name` for live `WM_COPYDATA`-captured icons so
/// `invoke_tray_icon` can dispatch real native left/right-click callbacks directly to the owner.
const CAPTURED_PREFIX: &str = "mako-tray:";

fn bstr_to_string(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

static LAST_SELF_TASKBAR_BROADCAST_MS: AtomicU64 = AtomicU64::new(0);

fn mark_self_taskbar_broadcast() {
    LAST_SELF_TASKBAR_BROADCAST_MS.store(now_epoch_ms(), Ordering::Release);
}

/// Returns `true` for 800 ms after Mako's own `Shell_TrayWnd` proxy broadcasts `TaskbarCreated`
/// so `dock_wnd_proc` does not mistake it for an Explorer restart.
pub(crate) fn is_recent_self_taskbar_broadcast() -> bool {
    let last = LAST_SELF_TASKBAR_BROADCAST_MS.load(Ordering::Acquire);
    last != 0 && now_epoch_ms().saturating_sub(last) < 800
}

/// How the user wants to activate a System Tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// Primary click (left-click / Enter / Space): invokes the app's default tray action.
    Primary,
    /// Secondary click (right-click / Shift+F10 / Apps key): opens the icon's native context menu.
    ContextMenu,
}

/// Outcome of attempting to invoke a System Tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayInvokeOutcome {
    /// The icon's native callback or UIA invoke was delivered directly.
    Invoked,
    /// Fell back to restoring/focusing a top-level window owned by the same executable.
    FocusedWindow,
    /// Opened Windows' native tray overflow flyout as an accessible escape hatch.
    OpenedNativeOverflow,
    /// The tray icon could no longer be found (app likely exited).
    NotFound,
}

// ---------------------------------------------------------------------------
// Live WM_COPYDATA tray store & wire parser (zero injection, 0% CPU at idle)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CapturedIconKey {
    owner_hwnd: isize,
    u_id: u32,
}

#[derive(Debug, Clone)]
struct CapturedTrayIcon {
    owner_hwnd: isize,
    u_id: u32,
    callback_msg: u32,
    version: u32,
    hidden: bool,
    tooltip: String,
    exe_path: Option<String>,
    icon: Option<IconBitmap>,
    guid: Option<GUID>,
}

impl CapturedTrayIcon {
    fn stable_wire_id(&self) -> String {
        format!("{CAPTURED_PREFIX}{:x}:{}", self.owner_hwnd as usize, self.u_id)
    }
}

fn parse_captured_wire_id(raw: &str) -> Option<CapturedIconKey> {
    let rest = raw.strip_prefix(CAPTURED_PREFIX)?;
    let (hwnd_hex, uid_dec) = rest.split_once(':')?;
    let owner_hwnd = usize::from_str_radix(hwnd_hex, 16).ok()? as isize;
    let u_id = uid_dec.parse::<u32>().ok()?;
    Some(CapturedIconKey { owner_hwnd, u_id })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedTrayPacket {
    pub message: u32,
    pub owner_hwnd: isize,
    pub u_id: u32,
    pub flags: u32,
    pub callback_msg: u32,
    pub h_icon: isize,
    pub tooltip: String,
    pub state: u32,
    pub state_mask: u32,
    pub version: u32,
    pub guid: Option<GUID>,
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

/// Parses a `SHELLTRAYDATA` (`dwData == 1`) wire buffer sent by `shell32.dll` via `WM_COPYDATA`.
///
/// Windows always marshals `NOTIFYICONDATAW` over `WM_COPYDATA` with 32-bit sign-extended handles
/// (`u32` `hWnd` / `hIcon`) so 32-bit and 64-bit apps share one wire layout.
pub(crate) fn parse_shell_tray_copydata(bytes: &[u8]) -> Option<ParsedTrayPacket> {
    // 8-byte header (`dwSignature`, `dwMessage`) + minimum 32-bit `NOTIFYICONDATAW` fields up to `szTip`.
    if bytes.len() < 8 + 24 {
        return None;
    }
    let signature = read_u32_le(bytes, 0)?;
    if signature != SHELL_TRAY_SIGNATURE {
        return None;
    }
    let message = read_u32_le(bytes, 4)?;
    let nid = &bytes[8..];
    let cb_size = read_u32_le(nid, 0)? as usize;
    if cb_size < 24 || cb_size > nid.len() {
        return None;
    }
    // Sign-extend 32-bit Win32 handles to native pointer width (standard WOW64 handle rule).
    let owner_hwnd = read_u32_le(nid, 4)? as i32 as isize;
    let u_id = read_u32_le(nid, 8)?;
    let flags = read_u32_le(nid, 12)?;
    let callback_msg = read_u32_le(nid, 16)?;
    let h_icon = read_u32_le(nid, 20)? as i32 as isize;

    // `szTip` starts at offset 24: 64 WCHARs in NT4 (cbSize == 152) or 128 WCHARs in Win2K+ (>= 280).
    let tip_max_chars = if cb_size >= 280 {
        128
    } else if cb_size >= 152 {
        64
    } else {
        0
    };
    let mut tip_u16 = Vec::with_capacity(tip_max_chars);
    for i in 0..tip_max_chars {
        let Some(ch) = read_u16_le(nid, 24 + i * 2) else {
            break;
        };
        if ch == 0 {
            break;
        }
        tip_u16.push(ch);
    }
    let tooltip = sanitize_tray_tooltip(&String::from_utf16_lossy(&tip_u16));

    let state = if cb_size >= 284 {
        read_u32_le(nid, 280).unwrap_or(0)
    } else {
        0
    };
    let state_mask = if cb_size >= 288 {
        read_u32_le(nid, 284).unwrap_or(0)
    } else {
        0
    };
    let version = if cb_size >= 804 {
        read_u32_le(nid, 800).unwrap_or(0)
    } else {
        0
    };
    let guid = if (flags & NIF_GUID) != 0 && cb_size >= 952 {
        let d1 = read_u32_le(nid, 936)?;
        let d2 = read_u16_le(nid, 940)?;
        let d3 = read_u16_le(nid, 942)?;
        let d4: [u8; 8] = nid.get(944..952)?.try_into().ok()?;
        let g = GUID::from_values(d1, d2, d3, d4);
        (g != GUID::zeroed()).then_some(g)
    } else {
        None
    };

    Some(ParsedTrayPacket {
        message,
        owner_hwnd,
        u_id,
        flags,
        callback_msg,
        h_icon,
        tooltip,
        state,
        state_mask,
        version,
        guid,
    })
}

static LIVE_TRAY_STORE: OnceLock<Mutex<HashMap<CapturedIconKey, CapturedTrayIcon>>> =
    OnceLock::new();
static LIVE_NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static LIVE_NOTIFY_PENDING: AtomicBool = AtomicBool::new(false);
static ACTIVE_PROXY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Temporarily lowers Mako's hidden `Shell_TrayWnd` proxy below Explorer's topmost `Shell_TrayWnd`
/// while Mako itself calls `SHAppBarMessage`, preventing `shell32.dll` from routing Mako's own
/// AppBar registration (`ABM_NEW` / `ABM_SETPOS` / `ABM_SETSTATE`) back through our proxy thread.
pub(crate) fn with_tray_proxy_lowered<R>(f: impl FnOnce() -> R) -> R {
    let raw = ACTIVE_PROXY_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return f();
    }
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Clears `WS_EX_TOPMOST` on our own hidden proxy window so `FindWindowW("Shell_TrayWnd")`
    // resolves directly to Explorer's topmost `Shell_TrayWnd`.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
        )
    };
    let result = f();
    // SAFETY: Restores `WS_EX_TOPMOST` while keeping the proxy hidden.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
        )
    };
    result
}

fn live_store() -> &'static Mutex<HashMap<CapturedIconKey, CapturedTrayIcon>> {
    LIVE_TRAY_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn notify_dock_tray_changed() {
    let target_raw = LIVE_NOTIFY_HWND.load(Ordering::Acquire);
    if target_raw != 0
        && LIVE_NOTIFY_PENDING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        let target = HWND(target_raw as *mut c_void);
        // SAFETY: Lightweight coalesced notification to our own Dock UI HWND.
        if unsafe { PostMessageW(Some(target), WM_APP_TRAY_READY, WPARAM(0), LPARAM(0)) }.is_err() {
            LIVE_NOTIFY_PENDING.store(false, Ordering::Release);
        }
    }
}

fn handle_captured_packet(pkt: ParsedTrayPacket) {
    if pkt.owner_hwnd == 0 {
        return;
    }
    let owner = HWND(pkt.owner_hwnd as *mut c_void);
    let mut pid = 0u32;
    // SAFETY: Read-only process id query.
    unsafe { GetWindowThreadProcessId(owner, Some(&raw mut pid)) };
    if pid == std::process::id() {
        return;
    }

    let key = CapturedIconKey {
        owner_hwnd: pkt.owner_hwnd,
        u_id: pkt.u_id,
    };

    // Convert live `HICON` immediately while the sender's handle is guaranteed alive during `WM_COPYDATA`.
    let live_icon = if (pkt.flags & NIF_ICON) != 0 && pkt.h_icon != 0 {
        hicon_to_bitmap(HICON(pkt.h_icon as *mut c_void))
    } else {
        None
    };

    let Ok(mut map) = live_store().lock() else {
        return;
    };

    // Prune any icons whose owner window has since closed.
    map.retain(|k, _| unsafe { IsWindow(Some(HWND(k.owner_hwnd as *mut c_void))) }.as_bool());

    match pkt.message {
        NIM_DELETE => {
            if map.remove(&key).is_some() {
                drop(map);
                notify_dock_tray_changed();
            }
        }
        NIM_SETVERSION => {
            if let Some(entry) = map.get_mut(&key) {
                entry.version = pkt.version;
            }
        }
        NIM_ADD | NIM_MODIFY => {
            let exe_path = process_exe_path(pid);
            let entry = map.entry(key).or_insert_with(|| CapturedTrayIcon {
                owner_hwnd: pkt.owner_hwnd,
                u_id: pkt.u_id,
                callback_msg: 0,
                version: 0,
                hidden: false,
                tooltip: String::new(),
                exe_path: exe_path.clone(),
                icon: None,
                guid: None,
            });
            if entry.exe_path.is_none() {
                entry.exe_path = exe_path;
            }
            if (pkt.flags & NIF_MESSAGE) != 0 && pkt.callback_msg != 0 {
                entry.callback_msg = pkt.callback_msg;
            }
            if (pkt.flags & NIF_TIP) != 0 {
                entry.tooltip = pkt.tooltip;
            }
            if (pkt.flags & NIF_STATE) != 0 && (pkt.state_mask & NIS_HIDDEN) != 0 {
                entry.hidden = (pkt.state & NIS_HIDDEN) != 0;
            }
            if let Some(g) = pkt.guid {
                entry.guid = Some(g);
            }
            if let Some(bmp) = live_icon {
                entry.icon = Some(bmp);
            } else if entry.icon.is_none()
                && let Some(exe) = entry.exe_path.as_deref()
            {
                let stem_id = normalize_tray_pin_key(Some(exe), &entry.tooltip);
                entry.icon = cached_tray_icon(&stem_id, Some(exe));
            }
            drop(map);
            notify_dock_tray_changed();
        }
        _ => {}
    }
}

unsafe extern "system" fn tray_proxy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            // Always forward to Explorer's real `Shell_TrayWnd` so Windows' native taskbar and
            // external AppBars stay completely synchronized.
            let mut forwarded_result: usize = 0;
            if let Some(real_tray) = explorer_tray_window() {
                let mut res = 0usize;
                // SAFETY: Forwarding `WM_COPYDATA` synchronously while the caller's buffer is valid.
                let ok = unsafe {
                    SendMessageTimeoutW(
                        real_tray,
                        WM_COPYDATA,
                        wparam,
                        lparam,
                        SMTO_NORMAL,
                        2000,
                        Some(&raw mut res),
                    )
                };
                if ok.0 != 0 {
                    forwarded_result = res;
                }
            }

            let cds_ptr = lparam.0 as *const COPYDATASTRUCT;
            if !cds_ptr.is_null() {
                // SAFETY: Valid `COPYDATASTRUCT` pointer for the duration of `WM_COPYDATA`.
                let cds = unsafe { &*cds_ptr };
                if cds.dwData == SHELL_TRAY_COPYDATA_NOTIFY
                    && !cds.lpData.is_null()
                    && cds.cbData > 0
                    && cds.cbData <= 8192
                {
                    let slice = unsafe {
                        std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize)
                    };
                    if let Some(pkt) = parse_shell_tray_copydata(slice) {
                        handle_captured_packet(pkt);
                    }
                }
            }
            return LRESULT(forwarded_result as isize);
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            return LRESULT(0);
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn broadcast_taskbar_created() {
    mark_self_taskbar_broadcast();
    // SAFETY: Standard documented Windows shell broadcast requesting apps to re-register tray icons.
    let msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if msg != 0 {
        let _ = unsafe { SendNotifyMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0)) };
    }
}

struct TrayProxyHost {
    proxy_hwnd: Arc<AtomicIsize>,
    thread: Option<JoinHandle<()>>,
}

impl TrayProxyHost {
    fn start() -> Self {
        let proxy_hwnd = Arc::new(AtomicIsize::new(0));
        let slot = Arc::clone(&proxy_hwnd);
        let thread = std::thread::Builder::new()
            .name("mako-tray-host".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(tray_proxy_wnd_proc),
                    hInstance: hinst.into(),
                    lpszClassName: w!("Shell_TrayWnd"),
                    ..Default::default()
                };
                // SAFETY: Registers per-module `Shell_TrayWnd` proxy class (never alters Explorer).
                let atom = unsafe { RegisterClassW(&wc) };
                if atom == 0 {
                    return;
                }
                let Ok(hwnd) = (unsafe {
                    CreateWindowExW(
                        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        w!("Shell_TrayWnd"),
                        w!("MakoTrayProxy"),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(hinst.into()),
                        None,
                    )
                }) else {
                    let _ = unsafe { UnregisterClassW(w!("Shell_TrayWnd"), Some(hinst.into())) };
                    return;
                };
                crate::probe_dwm_visual::capture_log(&format!(
                    "system_tray: proxy Shell_TrayWnd ready hwnd={:#x}",
                    hwnd.0 as usize
                ));
                // Place at the top of Z-order while remaining completely hidden so `shell32.dll`'s
                // `FindWindowW("Shell_TrayWnd", NULL)` delivers `Shell_NotifyIcon` packets to our
                // forwarding proxy first.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
                    )
                };
                slot.store(hwnd.0 as isize, Ordering::Release);
                ACTIVE_PROXY_HWND.store(hwnd.0 as isize, Ordering::Release);

                // Ask already-running tray apps (Discord, OBS, Steam, qBittorrent, etc.) to
                // re-announce their tray icons through our forwarding proxy.
                broadcast_taskbar_created();

                let mut msg = MSG::default();
                // 0.00% CPU at idle: blocks in kernel until a `WM_COPYDATA` or `WM_CLOSE` arrives.
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                    let _ = unsafe { TranslateMessage(&msg) };
                    unsafe { DispatchMessageW(&msg) };
                }

                ACTIVE_PROXY_HWND.store(0, Ordering::Release);
                slot.store(0, Ordering::Release);
                let _ = unsafe { UnregisterClassW(w!("Shell_TrayWnd"), Some(hinst.into())) };
                // Hand tray ownership cleanly back to Explorer's real `Shell_TrayWnd`.
                broadcast_taskbar_created();
            })
            .ok();
        Self { proxy_hwnd, thread }
    }
}

impl Drop for TrayProxyHost {
    fn drop(&mut self) {
        let raw = self.proxy_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Clean asynchronous shutdown of our own hidden proxy window.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Registry metadata + Known Folder expansion + UIA XAML bridge supplement
// ---------------------------------------------------------------------------

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key was opened by `RegOpenKeyExW` and is owned exclusively here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Scoped COM MTA guard that never double-uninitializes if the calling thread already initialized
/// COM with a different apartment model (`RPC_E_CHANGED_MODE`).
/// COM on this thread, in the Multi-Threaded Apartment unless it is in another one already.
pub(crate) struct ScopedComGuard {
    should_uninit: bool,
}

impl ScopedComGuard {
    pub(crate) fn init() -> Self {
        // SAFETY: `CoInitializeEx` is safe per-thread; only call `CoUninitialize` on S_OK / S_FALSE.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ScopedComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Parsed metadata row from `HKCU\Control Panel\NotifyIconSettings\<id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotifyIconRegEntry {
    pub exe_path: String,
    pub exe_stem: String,
    pub initial_tooltip: String,
    pub is_promoted: bool,
}

/// Parses a leading Windows Known Folder GUID prefix such as
/// `{6D809377-6AF0-444B-8957-A3773F02200E}\obs-studio\bin\64bit\obs64.exe` into `(GUID, rest)`.
pub(crate) fn parse_known_folder_prefix(raw: &str) -> Option<(GUID, &str)> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') || trimmed.len() < 38 {
        return None;
    }
    let close = trimmed.find('}')?;
    if close != 37 {
        return None;
    }
    let guid_str = &trimmed[1..37];
    let guid = parse_guid_str(guid_str)?;
    let rest = trimmed[38..].trim_start_matches(['\\', '/']);
    Some((guid, rest))
}

fn parse_guid_str(s: &str) -> Option<GUID> {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5
        || parts[0].len() != 8
        || parts[1].len() != 4
        || parts[2].len() != 4
        || parts[3].len() != 4
        || parts[4].len() != 12
    {
        return None;
    }
    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let d4_hi = u16::from_str_radix(parts[3], 16).ok()?;
    let d4_lo = u64::from_str_radix(parts[4], 16).ok()?;
    let d4 = [
        (d4_hi >> 8) as u8,
        (d4_hi & 0xFF) as u8,
        ((d4_lo >> 40) & 0xFF) as u8,
        ((d4_lo >> 32) & 0xFF) as u8,
        ((d4_lo >> 24) & 0xFF) as u8,
        ((d4_lo >> 16) & 0xFF) as u8,
        ((d4_lo >> 8) & 0xFF) as u8,
        (d4_lo & 0xFF) as u8,
    ];
    Some(GUID::from_values(d1, d2, d3, d4))
}

/// Expands a `{KNOWN-FOLDER-GUID}\relative\path.exe` string using `SHGetKnownFolderPath`.
fn expand_known_folder_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((guid, rest)) = parse_known_folder_prefix(trimmed) {
        // SAFETY: `guid` is a valid stack value; returned `PWSTR` is freed via `CoTaskMemFree`.
        if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) } {
            let base = unsafe { pwstr.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
            if !base.is_empty() {
                return if rest.is_empty() {
                    base
                } else {
                    format!("{}\\{rest}", base.trim_end_matches(['\\', '/']))
                };
            }
        }
    }
    trimmed.to_string()
}

fn read_reg_string(hkey: HKEY, name: PCWSTR) -> Option<String> {
    let mut ty = REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    // SAFETY: Querying value size on a valid opened registry key.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name,
            None,
            Some(&raw mut ty),
            None,
            Some(&raw mut bytes),
        )
    };
    if rc.is_err() || bytes < 2 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        return None;
    }
    let u16_len = (bytes as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    let mut out_bytes = (u16_len * 2) as u32;
    // SAFETY: `buf` has exact byte capacity `out_bytes`.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name,
            None,
            Some(&raw mut ty),
            Some(buf.as_mut_ptr().cast()),
            Some(&raw mut out_bytes),
        )
    };
    if rc.is_err() {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn read_reg_dword(hkey: HKEY, name: PCWSTR) -> Option<u32> {
    let mut ty = REG_VALUE_TYPE::default();
    let mut value = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    // SAFETY: Reading a 4-byte DWORD from a valid opened registry key.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            name,
            None,
            Some(&raw mut ty),
            Some((&raw mut value).cast()),
            Some(&raw mut bytes),
        )
    };
    if rc.is_ok() && ty == REG_DWORD {
        Some(value)
    } else {
        None
    }
}

/// Reads Windows 11's `HKCU\Control Panel\NotifyIconSettings` registry table (read-only).
fn read_notify_icon_settings() -> Vec<NotifyIconRegEntry> {
    let mut root_raw = HKEY::default();
    // SAFETY: Read-only registry open on HKCU.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            NOTIFY_ICON_SETTINGS_SUBKEY,
            Some(0),
            KEY_READ,
            &raw mut root_raw,
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    let root = OwnedRegKey(root_raw);
    let mut entries = Vec::new();
    let mut name_buf = [0u16; 128];
    let mut index = 0u32;
    loop {
        let mut name_len = name_buf.len() as u32;
        // SAFETY: Enumerating subkey names into a fixed stack buffer.
        let rc = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &raw mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS || rc.is_err() {
            break;
        }
        index += 1;
        let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let sub_w = to_wide_null(&sub_name);
        let mut sub_raw = HKEY::default();
        // SAFETY: Read-only open of enumerated subkey.
        if unsafe {
            RegOpenKeyExW(
                root.0,
                PCWSTR(sub_w.as_ptr()),
                Some(0),
                KEY_READ,
                &raw mut sub_raw,
            )
        }
        .is_err()
        {
            continue;
        }
        let sub = OwnedRegKey(sub_raw);
        let Some(raw_exe) = read_reg_string(sub.0, w!("ExecutablePath")) else {
            continue;
        };
        let exe_path = expand_known_folder_path(&raw_exe);
        let exe_stem = Path::new(&exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if exe_stem.is_empty() {
            continue;
        }
        let initial_tooltip = read_reg_string(sub.0, w!("InitialTooltip"))
            .map(|t| sanitize_tray_tooltip(&t))
            .unwrap_or_default();
        let is_promoted = read_reg_dword(sub.0, w!("IsPromoted")).unwrap_or(0) != 0;
        entries.push(NotifyIconRegEntry {
            exe_path,
            exe_stem,
            initial_tooltip,
            is_promoted,
        });
    }
    entries
}

/// Returns `true` if a button inside `Shell_TrayWnd` belongs to the Windows taskbar app strip
/// (Start, Search, Task View, Widgets, pinned/running taskbar apps) rather than the System Tray.
pub(crate) fn is_taskbar_strip_button(automation_id: &str, class_name: &str) -> bool {
    let aid_lc = automation_id.trim().to_ascii_lowercase();
    let cls_lc = class_name.trim().to_ascii_lowercase();

    if aid_lc.starts_with("appid:")
        || aid_lc.contains("startbutton")
        || aid_lc.contains("searchbutton")
        || aid_lc.contains("taskviewbutton")
        || aid_lc.contains("widgetsbutton")
        || aid_lc.contains("copilot")
        || aid_lc.contains("chatbutton")
    {
        return true;
    }
    if cls_lc.contains("tasklistbutton")
        || cls_lc.contains("taskbar.")
        || cls_lc.contains("experience")
    {
        return true;
    }
    false
}

/// Matches a live tray tooltip against `NotifyIconSettings` (and optional running exe paths)
/// to recover the most accurate executable path for high-DPI icon extraction & stable pinning.
pub(crate) fn match_tray_exe_path(
    clean_tooltip: &str,
    reg_entries: &[NotifyIconRegEntry],
    running_exes: &[String],
) -> Option<String> {
    let tip_lc = clean_tooltip.trim().to_ascii_lowercase();
    if tip_lc.is_empty() {
        return None;
    }
    let first_segment = tip_lc
        .split(['·', '-', '—', ':', '('])
        .next()
        .unwrap_or(&tip_lc)
        .trim();

    let mut best: Option<(i32, String)> = None;
    let mut consider = |score: i32, path: &str| {
        if score <= 0 {
            return;
        }
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, path.to_string()));
        }
    };

    let running_stems: HashSet<String> = running_exes
        .iter()
        .filter_map(|p| {
            Path::new(p)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
        })
        .collect();

    for entry in reg_entries {
        if entry.exe_stem == "explorer" {
            continue;
        }
        let running_bonus = if running_stems.contains(&entry.exe_stem) {
            12
        } else {
            0
        };
        let reg_tip = entry.initial_tooltip.to_ascii_lowercase();
        if !reg_tip.is_empty() {
            if reg_tip == tip_lc {
                consider(100 + running_bonus, &entry.exe_path);
            } else if tip_lc.starts_with(&reg_tip) || reg_tip.starts_with(&tip_lc) {
                consider(82 + running_bonus, &entry.exe_path);
            } else if !first_segment.is_empty()
                && first_segment.len() >= 3
                && (reg_tip.contains(first_segment) || first_segment.contains(&reg_tip))
            {
                consider(68 + running_bonus, &entry.exe_path);
            }
        }
        let stem = &entry.exe_stem;
        let stem_alpha: String = stem.chars().take_while(|c| c.is_alphabetic()).collect();
        if tip_lc == *stem || first_segment == *stem {
            consider(86 + running_bonus, &entry.exe_path);
        } else if stem.len() >= 3 && (tip_lc.contains(stem) || first_segment.contains(stem)) {
            consider(64 + running_bonus, &entry.exe_path);
        } else if stem_alpha.len() >= 3
            && (first_segment == stem_alpha || first_segment.starts_with(&stem_alpha))
        {
            consider(52 + running_bonus, &entry.exe_path);
        }
    }

    for exe in running_exes {
        let Some(stem) = Path::new(exe)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if stem == "explorer" || stem.len() < 3 {
            continue;
        }
        if tip_lc == stem || first_segment == stem {
            consider(80, exe);
        } else if tip_lc.contains(&stem) {
            consider(56, exe);
        }
    }

    best.map(|(_, path)| path)
}

/// Derives a crisp, short title for a tray item from its live tooltip and optional exe path.
pub(crate) fn derive_tray_title(clean_tooltip: &str, exe_path: Option<&str>) -> String {
    let seg = clean_tooltip
        .split(['·', '—'])
        .next()
        .unwrap_or(clean_tooltip)
        .trim();
    if !seg.is_empty() && seg.chars().count() <= 34 {
        return seg.to_string();
    }
    if let Some(exe) = exe_path {
        let from_exe = display_name_from_exe(exe, seg);
        if !from_exe.is_empty() && !from_exe.eq_ignore_ascii_case("app") {
            return from_exe;
        }
    }
    seg.chars().take(34).collect::<String>().trim().to_string()
}

/// Bounded in-memory cache of resolved System Tray icon bitmaps (zero disk I/O after first hit).
static TRAY_ICON_CACHE: OnceLock<Mutex<HashMap<String, IconBitmap>>> = OnceLock::new();

fn cached_tray_icon(id: &str, exe_path: Option<&str>) -> Option<IconBitmap> {
    let exe = exe_path?;
    if !Path::new(exe).exists() {
        return None;
    }
    let cache = TRAY_ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(bmp) = guard.get(id)
    {
        return Some(bmp.clone());
    }
    let bmp = extract_tray_icon_bitmap(id, exe, TRAY_ICON_BITMAP_PX);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_TRAY_ICON_CACHE {
            guard.clear();
        }
        guard.insert(id.to_string(), bmp.clone());
    }
    Some(bmp)
}

fn process_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Read-only limited process query, closed immediately.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &raw mut len,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if ok && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

fn collect_running_window_exes() -> Vec<String> {
    struct State {
        pids: HashSet<u32>,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut State) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
        if pid != 0 {
            state.pids.insert(pid);
        }
        BOOL(1)
    }
    let mut state = State {
        pids: HashSet::new(),
    };
    let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM(&raw mut state as isize)) };
    let mut exes = Vec::new();
    let mut seen = HashSet::new();
    for pid in state.pids {
        if let Some(path) = process_exe_path(pid) {
            let key = path.to_ascii_lowercase();
            if seen.insert(key) {
                exes.push(path);
            }
        }
    }
    exes
}

/// Returns Explorer's tray host windows (plus their Windows 11 XAML `DesktopWindowContentBridge`
/// child windows where `NotifyItemIcon` buttons actually live).
fn uia_tray_host_windows() -> Vec<(HWND, bool)> {
    let mut out = Vec::new();
    let mut push_with_bridges = |hwnd: HWND, is_overflow: bool| {
        if hwnd.is_invalid() {
            return;
        }
        out.push((hwnd, is_overflow));
        // Windows 11 22H2/23H2/24H2+ XAML islands host tray icons inside child bridge HWNDs.
        let mut prev = HWND::default();
        for _ in 0..8 {
            let Ok(bridge) = (unsafe {
                FindWindowExW(
                    Some(hwnd),
                    Some(prev),
                    w!("Windows.UI.Composition.DesktopWindowContentBridge"),
                    PCWSTR::null(),
                )
            }) else {
                break;
            };
            if bridge.is_invalid() {
                break;
            }
            out.push((bridge, is_overflow));
            prev = bridge;
        }
    };

    if let Some(explorer_tray) = explorer_tray_window() {
        push_with_bridges(explorer_tray, false);
    }
    for cls in [
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
    ] {
        if let Ok(hwnd) = unsafe { FindWindowW(cls, PCWSTR::null()) }
            && !hwnd.is_invalid()
        {
            push_with_bridges(hwnd, true);
        }
    }
    out
}

fn create_uia() -> Option<IUIAutomation> {
    // SAFETY: Standard in-process COM instantiation of Windows UI Automation.
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()
}

/// Returns all live third-party System Tray icons by combining:
/// 1. Live `WM_COPYDATA` captured icons (both visible and overflow, with real `HICON` + callbacks);
/// 2. Explorer XAML bridge UIA supplement for any packaged app that ignored `TaskbarCreated`.
pub fn query_tray_icons(pinned_keys: &[String]) -> Vec<TrayIconEntry> {
    let mut uia = None;
    query_tray_icons_with_uia(pinned_keys, &mut uia)
}

fn query_tray_icons_with_uia(
    pinned_keys: &[String],
    uia_slot: &mut Option<IUIAutomation>,
) -> Vec<TrayIconEntry> {
    let mut items: Vec<TrayIconEntry> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_tips: HashSet<String> = HashSet::new();

    // 1. Primary live icons captured directly via our forwarding `Shell_TrayWnd` proxy.
    if let Ok(mut map) = live_store().lock() {
        map.retain(|k, _| unsafe { IsWindow(Some(HWND(k.owner_hwnd as *mut c_void))) }.as_bool());
        for cap in map.values() {
            if cap.hidden {
                continue;
            }
            let exe_path = cap.exe_path.clone();
            let clean_tip = sanitize_tray_tooltip(&cap.tooltip);
            let title = if !clean_tip.is_empty() {
                derive_tray_title(&clean_tip, exe_path.as_deref())
            } else if let Some(exe) = exe_path.as_deref() {
                display_name_from_exe(exe, "")
            } else {
                continue;
            };
            if title.is_empty()
                || is_builtin_windows_tray_item(&title, "", "")
                || is_builtin_windows_tray_exe(exe_path.as_deref(), &clean_tip)
            {
                continue;
            }
            let id = normalize_tray_pin_key(exe_path.as_deref(), &title);
            let icon = cap
                .icon
                .clone()
                .or_else(|| cached_tray_icon(&id, exe_path.as_deref()));
            let is_pinned = pinned_keys
                .iter()
                .any(|k| k.trim().eq_ignore_ascii_case(&id));
            seen_ids.insert(id.clone());
            if !clean_tip.is_empty() {
                seen_tips.insert(clean_tip.to_ascii_lowercase());
            }
            seen_tips.insert(title.to_ascii_lowercase());

            items.push(TrayIconEntry {
                id,
                title: title.clone(),
                tooltip: if clean_tip.is_empty() { title } else { clean_tip },
                uia_name: cap.stable_wire_id(),
                exe_path,
                icon,
                is_overflow: false,
                is_pinned,
            });
        }
    }

    // 2. Secondary UIA supplement (catches any Win11 XAML icon that ignored `TaskbarCreated`).
    let _com = ScopedComGuard::init();
    if uia_slot.is_none() {
        *uia_slot = create_uia();
    }
    let button_cond = uia_slot.as_ref().and_then(|uia| {
        unsafe {
            uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0),
            )
        }
        .ok()
    });
    if button_cond.is_none() {
        *uia_slot = None;
    }
    if let (Some(uia), Some(button_cond)) = (uia_slot.as_ref(), button_cond)
    {
        let reg_entries = read_notify_icon_settings();
        let running_exes = collect_running_window_exes();
        for (hwnd, is_overflow) in uia_tray_host_windows() {
            let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
                continue;
            };
            let Ok(elements) = (unsafe { root.FindAll(TreeScope_Descendants, &button_cond) })
            else {
                continue;
            };
            let count = unsafe { elements.Length() }.unwrap_or(0);
            for i in 0..count {
                let Ok(el) = (unsafe { elements.GetElement(i) }) else {
                    continue;
                };
                let raw_name = unsafe { el.CurrentName() }
                    .map(|b| bstr_to_string(&b))
                    .unwrap_or_default();
                if raw_name.trim().is_empty() {
                    continue;
                }
                let aid = unsafe { el.CurrentAutomationId() }
                    .map(|b| bstr_to_string(&b))
                    .unwrap_or_default();
                let cls = unsafe { el.CurrentClassName() }
                    .map(|b| bstr_to_string(&b))
                    .unwrap_or_default();

                if is_builtin_windows_tray_item(&raw_name, &aid, &cls) {
                    continue;
                }
                if !is_overflow {
                    if is_taskbar_strip_button(&aid, &cls) {
                        continue;
                    }
                    let aid_lc = aid.to_ascii_lowercase();
                    let cls_lc = cls.to_ascii_lowercase();
                    let looks_like_tray = aid_lc.contains("notify")
                        || cls_lc.contains("notify")
                        || cls_lc.contains("systemtray")
                        || cls_lc.contains("toolbar");
                    if !looks_like_tray {
                        continue;
                    }
                }

                let clean_tooltip = sanitize_tray_tooltip(&raw_name);
                if clean_tooltip.is_empty() {
                    continue;
                }
                let tip_lc = clean_tooltip.to_ascii_lowercase();
                if seen_tips.contains(&tip_lc) {
                    continue;
                }

                let exe_path = match_tray_exe_path(&clean_tooltip, &reg_entries, &running_exes);
                if is_builtin_windows_tray_exe(exe_path.as_deref(), &clean_tooltip) {
                    continue;
                }
                let title = derive_tray_title(&clean_tooltip, exe_path.as_deref());
                let id = normalize_tray_pin_key(exe_path.as_deref(), &title);
                if seen_ids.contains(&id) {
                    continue;
                }
                seen_ids.insert(id.clone());
                seen_tips.insert(tip_lc);

                let icon = cached_tray_icon(&id, exe_path.as_deref());
                let is_pinned = pinned_keys
                    .iter()
                    .any(|k| k.trim().eq_ignore_ascii_case(&id));
                items.push(TrayIconEntry {
                    id,
                    title,
                    tooltip: clean_tooltip,
                    uia_name: raw_name,
                    exe_path,
                    icon,
                    is_overflow,
                    is_pinned,
                });
            }
        }
    }

    // Order: pinned items first (following the user's saved pin order), then alphabetical by title.
    items.sort_by(|a, b| {
        let pin_pos = |id: &str| {
            pinned_keys
                .iter()
                .position(|k| k.trim().eq_ignore_ascii_case(id))
        };
        match (pin_pos(&a.id), pin_pos(&b.id)) {
            (Some(pa), Some(pb)) => pa.cmp(&pb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a
                .title
                .to_ascii_lowercase()
                .cmp(&b.title.to_ascii_lowercase()),
        }
    });

    items
}

fn dispatch_captured_callback(key: CapturedIconKey, action: TrayAction) -> Option<TrayInvokeOutcome> {
    let cap = live_store().lock().ok()?.get(&key).cloned()?;
    let owner = HWND(cap.owner_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(owner)) }.as_bool() {
        if let Ok(mut map) = live_store().lock() {
            map.remove(&key);
        }
        return None;
    }
    if cap.callback_msg == 0 {
        return None;
    }

    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    // Required by Win32 `TrackPopupMenu` so third-party tray menus take focus and dismiss cleanly.
    let _ = unsafe { SetForegroundWindow(owner) };

    let post = |event_msg: u32| {
        if cap.version >= NOTIFYICON_VERSION_4 {
            let wp = ((pt.x as i16 as u16) as usize) | (((pt.y as i16 as u16) as usize) << 16);
            let lp = ((event_msg as u16) as usize) | (((cap.u_id as u16) as usize) << 16);
            // SAFETY: Standard Win32 `NOTIFYICON_VERSION_4` tray callback delivery.
            let _ = unsafe { PostMessageW(Some(owner), cap.callback_msg, WPARAM(wp), LPARAM(lp as isize)) };
        } else {
            // SAFETY: Standard legacy `Shell_NotifyIcon` tray callback delivery.
            let _ = unsafe {
                PostMessageW(
                    Some(owner),
                    cap.callback_msg,
                    WPARAM(cap.u_id as usize),
                    LPARAM(event_msg as isize),
                )
            };
        }
    };

    match action {
        TrayAction::Primary => {
            post(WM_LBUTTONDOWN);
            post(WM_LBUTTONUP);
            if cap.version >= NOTIFYICON_VERSION_4 {
                post(NIN_SELECT);
            }
        }
        TrayAction::ContextMenu => {
            post(WM_RBUTTONDOWN);
            post(WM_RBUTTONUP);
            if cap.version >= NOTIFYICON_VERSION_4 {
                post(WM_CONTEXTMENU);
            }
        }
    }
    Some(TrayInvokeOutcome::Invoked)
}

fn find_live_uia_element(
    uia: &IUIAutomation,
    uia_name: &str,
) -> Option<(HWND, IUIAutomationElement)> {
    let button_cond = unsafe {
        uia.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )
    }
    .ok()?;
    let target_clean = sanitize_tray_tooltip(uia_name).to_ascii_lowercase();

    for (hwnd, is_overflow) in uia_tray_host_windows() {
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
            continue;
        };
        let Ok(elements) = (unsafe { root.FindAll(TreeScope_Descendants, &button_cond) }) else {
            continue;
        };
        let count = unsafe { elements.Length() }.unwrap_or(0);
        for i in 0..count {
            let Ok(el) = (unsafe { elements.GetElement(i) }) else {
                continue;
            };
            let raw_name = unsafe { el.CurrentName() }
                .map(|b| bstr_to_string(&b))
                .unwrap_or_default();
            if raw_name == uia_name
                || sanitize_tray_tooltip(&raw_name).to_ascii_lowercase() == target_clean
            {
                let aid = unsafe { el.CurrentAutomationId() }
                    .map(|b| bstr_to_string(&b))
                    .unwrap_or_default();
                let cls = unsafe { el.CurrentClassName() }
                    .map(|b| bstr_to_string(&b))
                    .unwrap_or_default();
                if !is_overflow && is_taskbar_strip_button(&aid, &cls) {
                    continue;
                }
                return Some((hwnd, el));
            }
        }
    }
    None
}

fn focus_window_by_exe(exe_path: &str) -> bool {
    let target = exe_path.trim().to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    struct Finder<'a> {
        target: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut Finder<'_>) };
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
        if let Some(path) = process_exe_path(pid)
            && path.to_ascii_lowercase() == state.target
        {
            state.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state = Finder {
        target: &target,
        found: None,
    };
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&raw mut state as isize)) };
    if let Some(hwnd) = state.found {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        return true;
    }
    false
}

fn send_key_chord(keys: &[VIRTUAL_KEY]) {
    let mut inputs = Vec::with_capacity(keys.len() * 2);
    for &vk in keys {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    ..Default::default()
                },
            },
        });
    }
    for &vk in keys.iter().rev() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
    }
    // SAFETY: Valid contiguous `INPUT` slice passed with exact element size.
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Invokes a System Tray icon (`Primary` left-click or `ContextMenu` right-click) without injection.
pub fn invoke_tray_icon(
    uia_name: &str,
    exe_path: Option<&str>,
    action: TrayAction,
) -> TrayInvokeOutcome {
    // 1. Direct native callback delivery for `WM_COPYDATA`-captured icons (works even when hidden!).
    if let Some(key) = parse_captured_wire_id(uia_name)
        && let Some(outcome) = dispatch_captured_callback(key, action)
    {
        return outcome;
    }

    // 2. UIA fallback for packaged/XAML-only icons.
    let _com = ScopedComGuard::init();
    if let Some(uia) = create_uia()
        && let Some((host_hwnd, el)) = find_live_uia_element(&uia, uia_name)
    {
        match action {
            TrayAction::Primary => {
                if let Ok(invoke) = unsafe {
                    el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                } && unsafe { invoke.Invoke() }.is_ok()
                {
                    return TrayInvokeOutcome::Invoked;
                }
            }
            TrayAction::ContextMenu => {
                if let Ok(el3) = windows::core::Interface::cast::<IUIAutomationElement3>(&el)
                    && unsafe { el3.ShowContextMenu() }.is_ok()
                {
                    return TrayInvokeOutcome::Invoked;
                }
                if unsafe { IsWindowVisible(host_hwnd) }.as_bool()
                    && unsafe { el.SetFocus() }.is_ok()
                {
                    send_key_chord(&[VK_APPS]);
                    return TrayInvokeOutcome::Invoked;
                }
                open_native_tray_overflow();
                return TrayInvokeOutcome::OpenedNativeOverflow;
            }
        }
    }

    if let Some(exe) = exe_path
        && matches!(action, TrayAction::Primary)
        && focus_window_by_exe(exe)
    {
        return TrayInvokeOutcome::FocusedWindow;
    }

    if matches!(action, TrayAction::ContextMenu) {
        open_native_tray_overflow();
        return TrayInvokeOutcome::OpenedNativeOverflow;
    }

    TrayInvokeOutcome::NotFound
}

/// Opens Windows' native System Tray overflow flyout as an escape hatch (zero injection).
pub fn open_native_tray_overflow() {
    let _com = ScopedComGuard::init();
    if let Some(uia) = create_uia()
        && let Some(tray_hwnd) = explorer_tray_window()
        && let Ok(root) = unsafe { uia.ElementFromHandle(tray_hwnd) }
        && let Ok(cond) = unsafe {
            uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0),
            )
        }
        && let Ok(elements) = unsafe { root.FindAll(TreeScope_Descendants, &cond) }
    {
        let count = unsafe { elements.Length() }.unwrap_or(0);
        for i in 0..count {
            let Ok(el) = (unsafe { elements.GetElement(i) }) else {
                continue;
            };
            let aid = unsafe { el.CurrentAutomationId() }
                .map(|b| bstr_to_string(&b))
                .unwrap_or_default();
            let cls = unsafe { el.CurrentClassName() }
                .map(|b| bstr_to_string(&b))
                .unwrap_or_default();
            if (aid.eq_ignore_ascii_case("SystemTrayIcon")
                || cls.to_ascii_lowercase().contains("showhiddenicons")
                || aid.to_ascii_lowercase().contains("chevron"))
                && let Ok(invoke) = unsafe {
                    el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                }
                && unsafe { invoke.Invoke() }.is_ok()
            {
                return;
            }
        }
    }

    send_key_chord(&[VK_LWIN, VK_B]);
    std::thread::sleep(Duration::from_millis(45));
    send_key_chord(&[VK_SPACE]);
}

// ---------------------------------------------------------------------------
// Event-driven background refresher + live Shell_TrayWnd proxy owner
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RefreshShared {
    pending_pins: Option<Vec<String>>,
    latest_items: Option<Vec<TrayIconEntry>>,
    stop: bool,
}

impl RefreshShared {
    /// What was found last, if not taken yet. With `news` the thread is to look again, whatever
    /// it found before.
    fn take(&mut self, news: bool, pinned_keys: &[String]) -> Option<Vec<TrayIconEntry>> {
        if news {
            self.pending_pins = Some(pinned_keys.to_vec());
        }
        self.latest_items.take()
    }
}

/// Owns the live `Shell_TrayWnd` `WM_COPYDATA` proxy host AND offloads tray snapshot merging off
/// the 120 Hz Dock/Menu Bar UI thread (`0.00%` CPU at idle).
pub struct AsyncTrayRefresher {
    _proxy: TrayProxyHost,
    shared: Arc<(Mutex<RefreshShared>, Condvar)>,
    last_request: Option<Instant>,
    thread: Option<JoinHandle<()>>,
}

impl AsyncTrayRefresher {
    pub fn start(notify_hwnd: HWND) -> Self {
        LIVE_NOTIFY_HWND.store(notify_hwnd.0 as isize, Ordering::Release);
        LIVE_NOTIFY_PENDING.store(false, Ordering::Release);
        let _proxy = TrayProxyHost::start();

        let shared = Arc::new((Mutex::new(RefreshShared::default()), Condvar::new()));
        let bg = Arc::clone(&shared);
        let hwnd_raw = notify_hwnd.0 as isize;
        let thread = std::thread::Builder::new()
            .name("mako-tray-sync".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _com = ScopedComGuard::init();
                let mut uia_cache: Option<IUIAutomation> = None;
                let (lock, wake) = &*bg;
                loop {
                    let pins = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        while guard.pending_pins.is_none() && !guard.stop {
                            guard = match wake.wait(guard) {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                        }
                        if guard.stop {
                            break;
                        }
                        guard.pending_pins.take().unwrap_or_default()
                    };
                    let snapshot = query_tray_icons_with_uia(&pins, &mut uia_cache);
                    if let Ok(mut guard) = lock.lock() {
                        guard.latest_items = Some(snapshot);
                    }
                    if hwnd_raw != 0 {
                        let target = HWND(hwnd_raw as *mut c_void);
                        let _ = unsafe {
                            PostMessageW(Some(target), WM_APP_TRAY_READY, WPARAM(0), LPARAM(0))
                        };
                    }
                }
                // Release the cached UIA COM proxy before `_com` calls `CoUninitialize`.
                drop(uia_cache);
            })
            .ok();
        Self {
            _proxy,
            shared,
            last_request: None,
            thread,
        }
    }

    /// Requests an asynchronous tray refresh. Coalesces rapid triggers unless `force` is `true`.
    pub fn request_refresh(&mut self, pinned_keys: &[String], force: bool) {
        if !force
            && self
                .last_request
                .is_some_and(|t| t.elapsed() < REFRESH_DEBOUNCE)
        {
            return;
        }
        self.last_request = Some(Instant::now());
        let (lock, wake) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.pending_pins = Some(pinned_keys.to_vec());
            wake.notify_one();
        }
    }

    /// Takes the most recent finished tray snapshot. Woken by the real-time `WM_COPYDATA` proxy,
    /// it asks for a new one, which comes with a `WM_APP_TRAY_READY` of its own: looking at the
    /// tray takes tens of milliseconds, too long for the thread the Dock is drawn on.
    pub fn take_latest(&self, pinned_keys: &[String]) -> Option<Vec<TrayIconEntry>> {
        let proxy_woke = LIVE_NOTIFY_PENDING.swap(false, Ordering::AcqRel);
        let (lock, wake) = &*self.shared;
        let found = lock.lock().ok()?.take(proxy_woke, pinned_keys);
        if proxy_woke {
            wake.notify_one();
        }
        found
    }
}

impl Drop for AsyncTrayRefresher {
    fn drop(&mut self) {
        LIVE_NOTIFY_HWND.store(0, Ordering::Release);
        let (lock, wake) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.stop = true;
            wake.notify_one();
        }
        let _ = self.thread.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_of_the_tray_are_looked_at_by_the_thread_behind_and_never_lost() {
        let pins = ["one".to_string()];
        let mut shared = RefreshShared::default();
        assert!(shared.take(false, &pins).is_none());
        assert!(shared.pending_pins.is_none(), "with no news nothing is asked");
        assert!(shared.take(true, &pins).is_none(), "nobody waits for it");
        assert_eq!(shared.pending_pins.take().as_deref(), Some(&pins[..]));
        // It found something, and then there were news again.
        shared.latest_items = Some(Vec::new());
        assert!(shared.take(true, &pins).is_some());
        assert!(shared.pending_pins.is_some(), "what was found is from before them");
    }

    #[allow(clippy::too_many_arguments)]
    fn build_fake_shell_tray_packet(
        message: u32,
        owner_hwnd: u32,
        u_id: u32,
        flags: u32,
        callback_msg: u32,
        tip: &str,
        state: u32,
        state_mask: u32,
        version: u32,
    ) -> Vec<u8> {
        let mut buf = vec![0u8; 8 + 956];
        buf[0..4].copy_from_slice(&SHELL_TRAY_SIGNATURE.to_le_bytes());
        buf[4..8].copy_from_slice(&message.to_le_bytes());
        let nid = &mut buf[8..];
        nid[0..4].copy_from_slice(&956u32.to_le_bytes());
        nid[4..8].copy_from_slice(&owner_hwnd.to_le_bytes());
        nid[8..12].copy_from_slice(&u_id.to_le_bytes());
        nid[12..16].copy_from_slice(&flags.to_le_bytes());
        nid[16..20].copy_from_slice(&callback_msg.to_le_bytes());
        for (i, ch) in tip.encode_utf16().take(127).enumerate() {
            nid[24 + i * 2..26 + i * 2].copy_from_slice(&ch.to_le_bytes());
        }
        nid[280..284].copy_from_slice(&state.to_le_bytes());
        nid[284..288].copy_from_slice(&state_mask.to_le_bytes());
        nid[800..804].copy_from_slice(&version.to_le_bytes());
        buf
    }

    #[test]
    fn parses_shell_tray_copydata_packets_and_rejects_bad_signatures() {
        let raw = build_fake_shell_tray_packet(
            NIM_ADD,
            0x0012_3456,
            7,
            NIF_MESSAGE | NIF_TIP | NIF_STATE,
            0x8001,
            "Discord\nOnline",
            0,
            NIS_HIDDEN,
            NOTIFYICON_VERSION_4,
        );
        let parsed = parse_shell_tray_copydata(&raw).expect("valid SHELLTRAYDATA packet");
        assert_eq!(parsed.message, NIM_ADD);
        assert_eq!(parsed.owner_hwnd, 0x0012_3456);
        assert_eq!(parsed.u_id, 7);
        assert_eq!(parsed.callback_msg, 0x8001);
        assert_eq!(parsed.tooltip, "Discord · Online");
        assert_eq!(parsed.version, NOTIFYICON_VERSION_4);

        let mut bad = raw.clone();
        bad[0] ^= 0xFF;
        assert!(parse_shell_tray_copydata(&bad).is_none());
        assert!(parse_shell_tray_copydata(&raw[..16]).is_none());
    }

    #[test]
    fn captured_wire_id_round_trips_cleanly() {
        let key = CapturedIconKey {
            owner_hwnd: 0x000A_BCDE,
            u_id: 42,
        };
        let encoded = format!("{CAPTURED_PREFIX}{:x}:{}", key.owner_hwnd as usize, key.u_id);
        assert_eq!(parse_captured_wire_id(&encoded), Some(key));
        assert!(parse_captured_wire_id("Discord").is_none());
    }

    #[test]
    fn parses_known_folder_guid_prefixes_cleanly() {
        let raw = r"{6D809377-6AF0-444B-8957-A3773F02200E}\obs-studio\bin\64bit\obs64.exe";
        let (guid, rest) = parse_known_folder_prefix(raw).expect("valid GUID prefix");
        assert_eq!(guid.data1, 0x6D80_9377);
        assert_eq!(guid.data2, 0x6AF0);
        assert_eq!(guid.data3, 0x444B);
        assert_eq!(rest, r"obs-studio\bin\64bit\obs64.exe");

        assert!(parse_known_folder_prefix(r"X:\Apps\qBittorrent\qbittorrent.exe").is_none());
        assert!(parse_known_folder_prefix("{not-a-guid}\\foo.exe").is_none());
    }

    #[test]
    fn matches_tray_tooltips_against_registry_and_running_exes() {
        let reg = vec![
            NotifyIconRegEntry {
                exe_path: r"C:\Program Files\obs-studio\bin\64bit\obs64.exe".into(),
                exe_stem: "obs64".into(),
                initial_tooltip: String::new(),
                is_promoted: false,
            },
            NotifyIconRegEntry {
                exe_path: r"C:\Program Files\Parsec\parsecd.exe".into(),
                exe_stem: "parsecd".into(),
                initial_tooltip: "Parsec 150-104a".into(),
                is_promoted: false,
            },
            NotifyIconRegEntry {
                exe_path: r"X:\Apps\qBittorrent\qbittorrent.exe".into(),
                exe_stem: "qbittorrent".into(),
                initial_tooltip: String::new(),
                is_promoted: false,
            },
        ];
        let running = vec![r"C:\Program Files\obs-studio\bin\64bit\obs64.exe".into()];

        assert_eq!(
            match_tray_exe_path("Parsec 150-104a", &reg, &running).as_deref(),
            Some(r"C:\Program Files\Parsec\parsecd.exe")
        );
        assert_eq!(
            match_tray_exe_path("OBS Studio — Recording", &reg, &running).as_deref(),
            Some(r"C:\Program Files\obs-studio\bin\64bit\obs64.exe")
        );
        assert_eq!(
            match_tray_exe_path("qBittorrent v5.0", &reg, &running).as_deref(),
            Some(r"X:\Apps\qBittorrent\qbittorrent.exe")
        );
    }

    #[test]
    fn taskbar_strip_filter_excludes_pinned_taskbar_apps_but_keeps_notify_icons() {
        assert!(is_taskbar_strip_button(
            "Appid: Microsoft.VisualStudioCode",
            "Taskbar.TaskListButtonAutomationPeer"
        ));
        assert!(is_taskbar_strip_button("StartButton", "ToggleButton"));
        assert!(!is_taskbar_strip_button(
            "NotifyItemIcon",
            "SystemTray.NormalButton"
        ));
    }

    #[test]
    fn derive_tray_title_shortens_verbose_tooltips() {
        assert_eq!(derive_tray_title("Discord", None), "Discord");
        assert_eq!(
            derive_tray_title("OBS Studio · Recording (00:12:04)", None),
            "OBS Studio"
        );
        assert_eq!(
            derive_tray_title(
                "Microsoft 365 e o Office estão sendo instalados em segundo plano neste computador",
                Some(r"C:\Program Files\Office\OfficeClickToRun.exe")
            ),
            "Officeclicktorun"
        );
    }
}
