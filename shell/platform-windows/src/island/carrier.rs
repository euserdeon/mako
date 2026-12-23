//! Takes what is dropped on the island: files, pictures out of a page, and text. Windows keeps a
//! drag of the user's apps from the window of an administrator, so there a process with the user's
//! own rights lies over the island for as long as the drag goes on, unseen, and hands it over.
//! Nothing of it runs at any other time.

use std::cell::Cell;
use std::ffi::{OsString, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINTL, RECT, WPARAM};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW, GetWindowRect,
    HWND_TOPMOST, LWA_ALPHA, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, RegisterClassW, SMTO_ABORTIFHUNG, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SendMessageTimeoutW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_COPYDATA,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Ref, Result as WinResult, implement, w};

use super::files::Brought;
use super::pictures::{has_pictures, saved_pictures};
use crate::dock_drop::{data_has_files, extract_hdrop_paths};
use crate::ole_drag::{OleInitGuard, drag_button_is_down};

/// How Mako is started to do this, before the window of the island.
pub const CARRIES_FOR_ISLAND: &str = "--carries-for-island";
/// What files and a text come as.
const FILES: usize = 0x4D41_4B4F;
const TEXT: usize = 0x4D41_4B54;
/// A longer text is no thing to keep at hand.
const LONGEST: usize = 200_000;
const CF_UNICODETEXT: u16 = 13;
/// How often it follows the island, which grows as something is brought to it.
const EVERY: Duration = Duration::from_millis(30);
/// How long after the button came up the drop may still come.
const DROPS_WITHIN: Duration = Duration::from_millis(700);
/// No drag takes longer.
const AT_MOST: Duration = Duration::from_secs(120);

thread_local! {
    static CARRIED: Cell<bool> = const { Cell::new(false) };
}

#[implement(IDropTarget)]
struct Takes {
    /// The window of the island, and the one that lies over it or itself.
    island: isize,
    window: isize,
    /// There is something in it that can be kept.
    wanted: AtomicBool,
}

impl Takes {
    /// The tray only remembers where a file is: nothing is moved, so nobody is to delete it.
    fn effect(&self, effect: *mut DROPEFFECT) {
        if effect.is_null() {
            return;
        }
        // SAFETY: OLE gives a valid pointer, with what the source allows in it.
        unsafe {
            *effect = match *effect {
                _ if !self.wanted.load(Ordering::Relaxed) => DROPEFFECT_NONE,
                allowed if allowed.contains(DROPEFFECT_COPY) => DROPEFFECT_COPY,
                allowed => allowed & DROPEFFECT_LINK,
            };
        }
    }
}

impl IDropTarget_Impl for Takes_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let wanted = data.as_ref().is_some_and(|data| {
            data_has_files(data) || has_pictures(data) || has_text(data)
        });
        self.wanted.store(wanted, Ordering::Relaxed);
        self.effect(effect);
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        self.effect(effect);
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        self.effect(effect);
        if let Some(brought) = data.as_ref().and_then(brought) {
            let window = |raw: isize| HWND(raw as *mut c_void);
            hand_over(window(self.island), window(self.window), &brought);
        }
        CARRIED.set(true);
        Ok(())
    }
}

/// What of it can be kept: the files, or the pictures, or else the text.
fn brought(data: &IDataObject) -> Option<Brought> {
    let files = extract_hdrop_paths(data);
    let files = if files.is_empty() { saved_pictures(data) } else { files };
    if files.is_empty() { text_of(data).map(Brought::Text) } else { Some(Brought::Files(files)) }
}

fn text_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_UNICODETEXT,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_text(data: &IDataObject) -> bool {
    // SAFETY: Only asks.
    unsafe { data.QueryGetData(&text_format()) }.is_ok()
}

fn text_of(data: &IDataObject) -> Option<String> {
    // SAFETY: What is given is read within its size and let go of.
    unsafe {
        let mut medium = data.GetData(&text_format()).ok()?;
        let held = medium.u.hGlobal;
        let units = GlobalSize(held) / 2;
        let at = GlobalLock(held).cast::<u16>();
        let text = (!at.is_null()).then(|| {
            let all = std::slice::from_raw_parts(at, units);
            let end = all.iter().position(|unit| *unit == 0).unwrap_or(units);
            String::from_utf16_lossy(&all[..end.min(LONGEST)])
        });
        let _ = GlobalUnlock(held);
        ReleaseStgMedium(&mut medium);
        text.filter(|text| !text.trim().is_empty())
    }
}

/// Has the island take it by itself, where it has no more rights than who drags.
pub(super) struct Taking(HWND);

impl Taking {
    pub fn start(island: HWND) -> Option<Self> {
        let raw = island.0 as isize;
        let wanted = AtomicBool::new(false);
        let target: IDropTarget = Takes { island: raw, window: raw, wanted }.into();
        // SAFETY: This thread's own window, on a thread with OLE.
        unsafe { RegisterDragDrop(island, &target) }.ok().map(|()| Self(island))
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        // SAFETY: Registered with it.
        let _ = unsafe { RevokeDragDrop(self.0) };
    }
}

/// What to start Mako with, to carry for `island`.
pub(super) fn arguments(island: HWND) -> [OsString; 2] {
    [CARRIES_FOR_ISLAND.into(), (island.0 as isize).to_string().into()]
}

/// Carries for the island whose window is `island`, until the drag is over.
pub fn carry_for_island(island: &str) {
    if let Ok(island) = island.parse::<isize>() {
        carry(HWND(island as *mut c_void));
    }
}

pub(super) fn carry(island: HWND) {
    let Some(_ole) = OleInitGuard::init() else {
        return;
    };
    let (Some(mut at), Some(window)) = (place_of(island), make_window()) else {
        return;
    };
    let (over, wanted) = (window.0 as isize, AtomicBool::new(false));
    let target: IDropTarget = Takes { island: island.0 as isize, window: over, wanted }.into();
    // SAFETY: This thread's own window, on a thread with OLE; let go of before either goes.
    if unsafe { RegisterDragDrop(window, &target) }.is_ok() {
        put(window, at);
        let (begun, mut last_down) = (Instant::now(), Instant::now());
        while last_down.elapsed() < DROPS_WITHIN && begun.elapsed() < AT_MOST {
            wait();
            if CARRIED.take() {
                break;
            }
            if drag_button_is_down() {
                last_down = Instant::now();
            }
            let Some(now) = place_of(island) else {
                break;
            };
            if now != at || crate::z_order::is_covered(window, &[island]) {
                at = now;
                put(window, at);
            }
        }
        // SAFETY: Registered above.
        let _ = unsafe { RevokeDragDrop(window) };
    }
    // SAFETY: This thread's own window.
    let _ = unsafe { DestroyWindow(window) };
}

/// Where the island is. None for any other window, or once it is gone.
fn place_of(island: HWND) -> Option<RECT> {
    let (mut name, mut at) = ([0u16; 32], RECT::default());
    // SAFETY: Plain reads into buffers of their own.
    let length = unsafe { GetClassNameW(island, &mut name) }.max(0) as usize;
    // SAFETY: As above.
    unsafe { GetWindowRect(island, &mut at) }.ok()?;
    // SAFETY: A text of the program's own.
    let ours = unsafe { super::CLASS.as_wide() };
    (name[..length] == *ours).then_some(at)
}

fn put(window: HWND, at: RECT) {
    let (wide, tall) = (at.right - at.left, at.bottom - at.top);
    // SAFETY: This thread's own window.
    unsafe {
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), at.left, at.top, wide, tall, SWP_NOACTIVATE);
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: As any window has it.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// A window that is not seen, and that the pointer finds all the same.
fn make_window() -> Option<HWND> {
    let class = w!("MakoIslandCarrier");
    // SAFETY: A class and a window of this thread's own.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let (none, module) = (PCWSTR::null(), Some(module.into()));
        let window =
            CreateWindowExW(style, class, none, WS_POPUP, 0, 0, 1, 1, None, None, module, None)
                .ok()?;
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA);
        Some(window)
    }
}

/// Sleeps a little, or until OLE or Windows has something to say.
fn wait() {
    let mut message = MSG::default();
    // SAFETY: This thread's own queue.
    unsafe {
        let ms = EVERY.as_millis() as u32;
        MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
}

fn hand_over(island: HWND, from: HWND, brought: &Brought) {
    let (what, mut text) = match brought {
        Brought::Files(files) => (FILES, packed(files)),
        Brought::Text(text) => (TEXT, text.encode_utf16().collect()),
    };
    let data = COPYDATASTRUCT {
        dwData: what,
        cbData: (text.len() * 2) as u32,
        lpData: text.as_mut_ptr().cast(),
    };
    // SAFETY: Both outlive the call, which waits for the island to have read them.
    unsafe {
        SendMessageTimeoutW(
            island,
            WM_COPYDATA,
            WPARAM(from.0 as usize),
            LPARAM(&raw const data as isize),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        )
    };
}

/// Each path with a zero after it.
fn packed(files: &[PathBuf]) -> Vec<u16> {
    files.iter().flat_map(|file| crate::tracker::to_wide_null(&file.to_string_lossy())).collect()
}

fn unpacked(text: &[u16]) -> Vec<PathBuf> {
    text.split(|unit| *unit == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(String::from_utf16_lossy(path)))
        .collect()
}

/// What a `WM_COPYDATA` brings, if it is one of these.
pub(super) fn handed_over(lparam: LPARAM) -> Option<Brought> {
    // SAFETY: Windows has copied both the message's data and what it points to into this process.
    unsafe {
        let data = (lparam.0 as *const COPYDATASTRUCT).as_ref()?;
        if ![FILES, TEXT].contains(&data.dwData) {
            return None;
        }
        let bytes = match data.lpData.is_null() {
            true => &[][..],
            false => std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize),
        };
        let text: Vec<u16> =
            bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        Some(match data.dwData {
            FILES => Brought::Files(unpacked(&text)),
            _ => Brought::Text(String::from_utf16_lossy(&text)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_arrive_as_they_left_and_nothing_else_is_taken_for_them() {
        let files = [PathBuf::from("C:\\A folder\\ção.txt"), PathBuf::from("D:\\b")];
        let mut text = packed(&files);
        assert_eq!(unpacked(&text), files);
        let data = |what| COPYDATASTRUCT {
            dwData: what,
            cbData: (text.len() * 2) as u32,
            lpData: text.as_ptr().cast_mut().cast(),
        };
        let (ours, other) = (data(FILES), data(7));
        let handed = handed_over(LPARAM(&raw const ours as isize)).unwrap();
        assert_eq!(handed, Brought::Files(files.into()));
        let said: Vec<u16> = "Olá, você\r\n👋".encode_utf16().collect();
        let words = COPYDATASTRUCT {
            dwData: TEXT,
            cbData: (said.len() * 2) as u32,
            lpData: said.as_ptr().cast_mut().cast(),
        };
        let handed = handed_over(LPARAM(&raw const words as isize)).unwrap();
        assert_eq!(handed, Brought::Text("Olá, você\r\n👋".into()));
        assert_eq!(handed_over(LPARAM(&raw const other as isize)), None);
        assert_eq!(handed_over(LPARAM(0)), None);
        text.clear();
        assert!(unpacked(&text).is_empty());
    }

    #[test]
    fn it_carries_for_the_island_alone() {
        assert_eq!(place_of(HWND::default()), None);
        // Returns at once: there is no such window.
        carry_for_island("not a window");
        carry_for_island("0");
        let [flag, window] = arguments(HWND(77 as *mut c_void));
        assert_eq!((flag.to_str(), window.to_str()), (Some(CARRIES_FOR_ISLAND), Some("77")));
    }
}
