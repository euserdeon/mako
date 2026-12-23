//! The Windows virtual desktops, for Mission Control's Spaces.
//!
//! - What there is: the registry Explorer keeps (`Explorer\VirtualDesktops`, and the session's
//!   own key where Windows 10 keeps the one in front), read when Mission Control opens and again
//!   whenever it changes while open (`SpacesWatch`, an event, no polling).
//! - Which desktop a window is on: `IVirtualDesktopManager`, Windows' public interface.
//! - Going to a desktop, adding one or taking one away: Windows offers no public way, so its own
//!   keys are pressed (`Ctrl+Win+←/→`, `Ctrl+Win+D`, `Ctrl+Win+F4`), under Mission Control,
//!   which covers every display while it is open.
//! - The picture of each desktop: its own wallpaper, made small on a thread of its own.

use std::sync::mpsc::Sender;

use shell_core::{SpaceId, SpaceStep, Spaces, space_key_name};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET,
    REG_NOTIFY_CHANGE_NAME, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_D, VK_F4, VK_LEFT, VK_LWIN, VK_RIGHT,
};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, HSTRING, PCWSTR, w};

fn key_of(path: &str) -> HSTRING {
    HSTRING::from(path)
}

/// Where Explorer keeps the desktops.
const DESKTOPS_KEY_TEXT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";

/// A value of `HKCU\path`, as bytes.
fn read_binary(path: &HSTRING, value: PCWSTR) -> Option<Vec<u8>> {
    let mut size = 0u32;
    // SAFETY: Asks for the size, then reads into a buffer of that size.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, path, value, RRF_RT_REG_BINARY, None, None, Some(&mut size))
            != ERROR_SUCCESS
            || size == 0
        {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        let read = RegGetValueW(
            HKEY_CURRENT_USER,
            path,
            value,
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        );
        (read == ERROR_SUCCESS).then(|| {
            data.truncate(size as usize);
            data
        })
    }
}

/// A text value of `HKCU\path`.
fn read_text(path: &HSTRING, value: PCWSTR) -> Option<String> {
    let mut size = 0u32;
    // SAFETY: As in `read_binary`, in UTF-16 units.
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, path, value, RRF_RT_REG_SZ, None, None, Some(&mut size))
            != ERROR_SUCCESS
            || size < 2
        {
            return None;
        }
        let mut data = vec![0u16; size as usize / 2];
        let read = RegGetValueW(
            HKEY_CURRENT_USER,
            path,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        );
        if read != ERROR_SUCCESS {
            return None;
        }
        let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
        let text = String::from_utf16_lossy(&data[..end]);
        (!text.trim().is_empty()).then_some(text)
    }
}

/// The session's own key, where Windows 10 keeps the desktop in front (Windows 11 keeps it with
/// the others). The user's session is the one Explorer wrote there.
fn session_key() -> HSTRING {
    const SESSIONS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo";
    let mut session = String::new();
    // SAFETY: Reads the names of a key of the user's, closed after.
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(SESSIONS), None, KEY_READ, &mut key) == ERROR_SUCCESS {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, 0, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None)
                == ERROR_SUCCESS
            {
                session = String::from_utf16_lossy(&name[..len as usize]);
            }
            let _ = RegCloseKey(key);
        }
    }
    key_of(&format!(r"{SESSIONS}\{session}\VirtualDesktops"))
}

/// Desktops a test shows in place of Windows' own (it never makes real ones).
#[cfg(test)]
pub(super) static TEST_SPACES: std::sync::Mutex<Option<Spaces>> = std::sync::Mutex::new(None);

/// The desktops as Windows has them now, with the names given to them.
pub(super) fn read_spaces() -> Spaces {
    #[cfg(test)]
    if let Some(spaces) = TEST_SPACES.lock().ok().and_then(|test| test.clone()) {
        return spaces;
    }
    let desktops = HSTRING::from(DESKTOPS_KEY_TEXT);
    let ids = read_binary(&desktops, w!("VirtualDesktopIDs"));
    let current = read_binary(&desktops, w!("CurrentVirtualDesktop"))
        .or_else(|| read_binary(&session_key(), w!("CurrentVirtualDesktop")));
    let mut spaces = Spaces::from_registry(ids.as_deref(), current.as_deref());
    spaces.names = spaces
        .ids
        .iter()
        .map(|id| read_text(&desktop_key(id), w!("Name")))
        .collect();
    spaces
}


fn desktop_key(id: &SpaceId) -> HSTRING {
    key_of(&format!(r"{DESKTOPS_KEY_TEXT}\Desktops\{}", space_key_name(id)))
}

/// The wallpaper desktop `id` has of its own, when it has one.
pub(super) fn space_wallpaper(id: &SpaceId) -> Option<String> {
    read_text(&desktop_key(id), w!("Wallpaper"))
}

/// Windows' public way to tell which desktop a window is on.
pub(super) struct DesktopOf(Option<IVirtualDesktopManager>);

impl DesktopOf {
    /// On a thread where COM is set up.
    pub(super) fn new() -> Self {
        // SAFETY: An in-process COM object, released with this.
        Self(unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }.ok())
    }

    /// The desktop of `hwnd`; `None` for one on every desktop or when Windows cannot say.
    pub(super) fn of(&self, hwnd: HWND) -> Option<SpaceId> {
        let manager = self.0.as_ref()?;
        // SAFETY: A plain question about a window.
        let guid: GUID = unsafe { manager.GetWindowDesktopId(hwnd) }.ok()?;
        (guid != GUID::zeroed()).then(|| guid_bytes(&guid))
    }
}

/// Why DWM hides `hwnd`, if it does: `DWM_CLOAKED_APP` (1, the app hid it, as a suspended
/// packaged app's frame), `DWM_CLOAKED_SHELL` (2, Windows hid it: on another desktop, or a
/// packaged app that is not running), `DWM_CLOAKED_INHERITED` (4).
pub(super) fn cloak_flags(hwnd: HWND) -> u32 {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is exactly the attribute's size.
    let _ = unsafe {
        windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    cloaked
}

fn guid_bytes(guid: &GUID) -> SpaceId {
    let mut id = [0u8; 16];
    id[..4].copy_from_slice(&guid.data1.to_le_bytes());
    id[4..6].copy_from_slice(&guid.data2.to_le_bytes());
    id[6..8].copy_from_slice(&guid.data3.to_le_bytes());
    id[8..].copy_from_slice(&guid.data4);
    id
}

/// Tells when the desktops change: an event for the loop to wait on, set by Windows when
/// Explorer writes under its keys. Only while Mission Control is open.
pub(super) struct SpacesWatch {
    keys: Vec<HKEY>,
    event: HANDLE,
}

impl SpacesWatch {
    pub(super) fn start() -> Option<Self> {
        // SAFETY: An event and keys of this process, closed in `Drop`.
        unsafe {
            let event = CreateEventW(None, false, false, None).ok()?;
            let mut keys = Vec::new();
            for path in [HSTRING::from(DESKTOPS_KEY_TEXT), session_key()] {
                let mut key = HKEY::default();
                if RegOpenKeyExW(HKEY_CURRENT_USER, &path, None, KEY_READ | KEY_NOTIFY, &mut key) == ERROR_SUCCESS {
                    keys.push(key);
                }
            }
            let watch = Self { keys, event };
            watch.arm();
            Some(watch)
        }
    }

    pub(super) const fn handle(&self) -> HANDLE {
        self.event
    }

    /// Asks again for the next change (Windows tells of one only).
    pub(super) fn arm(&self) {
        for key in &self.keys {
            // SAFETY: Our own open key and event.
            let _ = unsafe {
                RegNotifyChangeKeyValue(
                    *key,
                    true,
                    REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME,
                    Some(self.event),
                    true,
                )
            };
        }
    }
}

impl Drop for SpacesWatch {
    fn drop(&mut self) {
        // SAFETY: Ours, closed once.
        unsafe {
            for key in self.keys.drain(..) {
                let _ = RegCloseKey(key);
            }
            let _ = windows::Win32::Foundation::CloseHandle(self.event);
        }
    }
}

/// Marks the keys pressed here, so they are known for Mission Control's.
const OURS: usize = 0x4D43_5350;

/// One of Windows' desktop keys, `Ctrl+Win+` it.
fn chord(step: SpaceStep) {
    let key = |vk: VIRTUAL_KEY, up: bool| {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        if matches!(vk, VK_LEFT | VK_RIGHT | VK_LWIN) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() },
            },
        }
    };
    let vk = match step {
        SpaceStep::Left => VK_LEFT,
        SpaceStep::Right => VK_RIGHT,
        SpaceStep::New => VK_D,
        SpaceStep::Close => VK_F4,
    };
    let keys = [
        key(VK_LWIN, false),
        key(VK_CONTROL, false),
        key(vk, false),
        key(vk, true),
        key(VK_CONTROL, true),
        key(VK_LWIN, true),
    ];
    // SAFETY: A contiguous slice of sized `INPUT`s.
    unsafe {
        SendInput(&keys, size_of::<INPUT>() as i32);
    }
}

/// How long Windows takes over one of its desktop keys before the next is pressed: a desktop
/// made or taken away takes longer than one gone to.
const fn settle_after(step: SpaceStep) -> std::time::Duration {
    match step {
        SpaceStep::Left | SpaceStep::Right => std::time::Duration::from_millis(90),
        SpaceStep::New | SpaceStep::Close => std::time::Duration::from_millis(320),
    }
}

/// Presses Windows' own desktop keys for `steps`, one after another, on a thread of its own: the
/// thread that holds Mission Control's keyboard hook must go on answering it meanwhile, or every
/// key on the system would wait for it. Tells the window `notify` with `message` once Windows
/// is done with them.
pub(super) fn press(steps: Vec<SpaceStep>, notify: HWND, message: u32) {
    let notify = notify.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-space-keys".into())
        .spawn(move || {
            for step in steps {
                chord(step);
                std::thread::sleep(settle_after(step));
            }
            // Explorer writes down where it is a moment after.
            std::thread::sleep(std::time::Duration::from_millis(150));
            // SAFETY: Posts to Mission Control's own window, from any thread.
            let _ = unsafe { PostMessageW(Some(HWND(notify as *mut _)), message, WPARAM(0), LPARAM(0)) };
        });
}

/// A desktop's picture, made small.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Picture {
    pub path: String,
    pub size: (u32, u32),
    /// Opaque `0xFFRRGGBB`, `size.0 * size.1`.
    pub pixels: Vec<u32>,
}

/// Makes the wallpapers at `paths` `size` large on a thread of its own, sends each back on
/// `done` and tells the window `notify` with `message`.
pub(super) fn make_pictures(
    paths: Vec<String>,
    size: (u32, u32),
    bounds: shell_core::ScreenRect,
    done: Sender<Picture>,
    notify: HWND,
    message: u32,
) {
    let notify = notify.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-space-pictures".into())
        .spawn(move || {
            let _com = crate::tracker::ComStaGuard::init();
            let base = crate::wallpaper::query_monitor_wallpaper(bounds);
            for path in paths {
                let mut spec = base.clone();
                spec.fingerprint.path.clone_from(&path);
                let Ok(decoded) = crate::wallpaper::decode_monitor_wallpaper_bgra(&spec, false) else {
                    continue;
                };
                let pixels = shrink(&decoded.pixels_bgra, (decoded.width, decoded.height), size);
                if done.send(Picture { path, size, pixels }).is_err() {
                    return;
                }
                // SAFETY: Posts to Mission Control's own window, from any thread.
                let _ = unsafe {
                    PostMessageW(Some(HWND(notify as *mut _)), message, WPARAM(0), LPARAM(0))
                };
            }
        });
}

/// `pixels` (`from`) made `to` large, each new pixel the mean of those it covers.
pub(super) fn shrink(pixels: &[u32], from: (u32, u32), to: (u32, u32)) -> Vec<u32> {
    let (fw, fh) = (from.0.max(1) as usize, from.1.max(1) as usize);
    let (tw, th) = (to.0.max(1) as usize, to.1.max(1) as usize);
    if pixels.len() < fw * fh {
        return vec![0xFF00_0000; tw * th];
    }
    let mut out = Vec::with_capacity(tw * th);
    for ty in 0..th {
        let (y0, y1) = (ty * fh / th, ((ty + 1) * fh / th).max(ty * fh / th + 1).min(fh));
        for tx in 0..tw {
            let (x0, x1) = (tx * fw / tw, ((tx + 1) * fw / tw).max(tx * fw / tw + 1).min(fw));
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            // A few samples a side: the pictures are small, the wallpapers large.
            let sy = ((y1 - y0) / 4).max(1);
            let sx = ((x1 - x0) / 4).max(1);
            for y in (y0..y1).step_by(sy) {
                for x in (x0..x1).step_by(sx) {
                    let px = pixels[y * fw + x];
                    r += u64::from((px >> 16) & 0xFF);
                    g += u64::from((px >> 8) & 0xFF);
                    b += u64::from(px & 0xFF);
                    n += 1;
                }
            }
            let n = n.max(1);
            out.push(0xFF00_0000 | (((r / n) as u32) << 16) | (((g / n) as u32) << 8) | (b / n) as u32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_the_mean_of_what_it_covers() {
        // Left half white, right half black, made 2x1.
        let pixels: Vec<u32> = (0..64).map(|i| if i % 8 < 4 { 0xFFFF_FFFF } else { 0xFF00_0000 }).collect();
        let small = shrink(&pixels, (8, 8), (2, 1));
        assert_eq!(small, vec![0xFFFF_FFFF, 0xFF00_0000]);
        assert_eq!(shrink(&[], (8, 8), (2, 2)).len(), 4, "nothing to shrink: black");
    }

    #[test]
    fn a_guid_is_written_as_windows_keeps_it() {
        let guid = GUID::from_u128(0x1B1B76DC_F00C_4690_8AD9_AA1EA0AF62BA);
        assert_eq!(space_key_name(&guid_bytes(&guid)), "{1B1B76DC-F00C-4690-8AD9-AA1EA0AF62BA}");
    }

    #[test]
    fn the_desktops_read_from_the_registry_are_never_none() {
        let spaces = read_spaces();
        assert!(!spaces.is_empty());
        assert!(spaces.current < spaces.len());
        assert_eq!(spaces.names.len(), spaces.len());
    }
}
