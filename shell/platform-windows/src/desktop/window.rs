//! The desktop's windows: one for each display, over Explorer's desktop and under every app, and
//! a hidden one that hears what Windows tells everybody.

use std::ffi::c_void;
use std::path::PathBuf;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_F4, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, HTCLIENT, HWND_BOTTOM, IDC_ARROW, IDC_IBEAM, LoadCursorW,
    MA_ACTIVATE, RegisterClassExW, RegisterWindowMessageW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetCursor, SetPropW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WINDOWPOS, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SYSKEYDOWN, WM_TIMECHANGE, WM_TIMER,
    WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use desktop_ui::Mods;

use super::app::{self, Input};
use super::drop_target::DropTarget;

/// Known to the rest of Mako as a desktop and no app's window: not in the Dock, the switcher or
/// the tiling, and not what covers a display.
pub(crate) const DESKTOP_CLASS: PCWSTR = w!("MakoDesktopWindow");
const HUB_CLASS: PCWSTR = w!("MakoDesktopHub");

/// A worker left something to read.
pub(super) const WM_APP_NEWS: u32 = 0x8000 + 1;
/// Something to do once no other message is being handled.
pub(super) const WM_APP_JOBS: u32 = 0x8000 + 2;
/// The display refreshed, and something moves.
pub(super) const WM_APP_FRAME: u32 = 0x8000 + 3;

/// A window of the desktop, gone with this.
pub(super) struct DesktopWindow {
    pub(super) hwnd: HWND,
    pub(super) rect: ScreenRect,
    drops: Option<DropTarget>,
}

impl DesktopWindow {
    /// Makes the window for the display at `place` of the list, shown under everything else.
    pub(super) fn new(place: usize, rect: ScreenRect, folder: PathBuf) -> windows::core::Result<Self> {
        register();
        // SAFETY: A window of this thread's, with a class registered above. `place` is handed
        // over as a number, not as a pointer.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                DESKTOP_CLASS,
                PCWSTR::null(),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                None,
                None,
                None,
                Some(place as *const c_void),
            )?
        };
        // SAFETY: Attributes and properties of the window just made.
        unsafe {
            // A window as large as the display is no app in full screen: without this, Windows
            // holds notifications back and takes its bars off while the desktop has the
            // keyboard.
            let _ = SetPropW(hwnd, w!("NonRudeHWND"), Some(HANDLE(std::ptr::without_provenance_mut(1))));
            let yes = TRUE;
            // Not `DWMWA_EXCLUDED_FROM_PEEK`: it takes the window out of DWM's shared visual too,
            // and the copy of the screen that window animations and the glass are drawn over would
            // have no icons.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const yes).cast(),
                size_of_val(&yes) as u32,
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE,
            );
        }
        Ok(Self {
            hwnd,
            rect,
            drops: DropTarget::register(hwnd, folder),
        })
    }

    pub(super) fn show(&self) {
        // SAFETY: Shows this thread's window and leaves the keyboard where it is.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
    }

    /// The display moved, or is of another size.
    pub(super) fn place(&mut self, rect: ScreenRect) {
        if self.rect == rect {
            return;
        }
        self.rect = rect;
        // SAFETY: Moves this thread's window, in its place of the stack.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
    }
}

impl Drop for DesktopWindow {
    fn drop(&mut self) {
        self.drops = None;
        // SAFETY: Destroys this thread's window, which takes no drops any more.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: Two classes of this process, with window procedures that live as long as it.
        unsafe {
            let module = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let mut class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(desktop_proc),
                hInstance: module,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: DESKTOP_CLASS,
                ..Default::default()
            };
            RegisterClassExW(&raw const class);
            class.lpfnWndProc = Some(hub_proc);
            class.lpszClassName = HUB_CLASS;
            RegisterClassExW(&raw const class);
        }
    });
}

/// The hidden window. It is never shown, but being a window of the desktop's own (and not one
/// for messages only) it hears Explorer start again, displays come and go, and disks.
pub(super) fn make_hub() -> windows::core::Result<HWND> {
    register();
    // SAFETY: As for the others.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            HUB_CLASS,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    }
}

fn held() -> Mods {
    // SAFETY: Reads the keys as they were at this message.
    let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    Mods {
        ctrl: down(VK_CONTROL.0),
        shift: down(VK_SHIFT.0),
        alt: down(VK_MENU.0),
    }
}

/// The pointer, in pixels of the window (it can be out of it while a press is held).
fn pointer(lparam: LPARAM) -> (i32, i32) {
    let (low, high) = (lparam.0 as u32 & 0xFFFF, (lparam.0 as u32) >> 16);
    (i32::from(low as u16 as i16), i32::from(high as u16 as i16))
}

unsafe extern "system" fn desktop_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: `lparam` is the creation's data, and holds the number given above.
        unsafe {
            let made = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, made.lpCreateParams as isize);
        }
    }
    // SAFETY: A number this window keeps.
    let place = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as usize;
    let input = match message {
        WM_LBUTTONDOWN => Input::Down(place, pointer(lparam), held(), 1),
        WM_LBUTTONDBLCLK => Input::Down(place, pointer(lparam), held(), 2),
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: Asks to be told when the pointer leaves this thread's own window.
            let _ = unsafe { TrackMouseEvent(&raw mut track) };
            Input::Move(place, pointer(lparam))
        }
        WM_MOUSELEAVE => Input::Leave(place),
        WM_LBUTTONUP => Input::Up,
        WM_CAPTURECHANGED | WM_CANCELMODE => Input::CaptureLost,
        WM_RBUTTONDOWN => Input::Menu(place, pointer(lparam)),
        WM_KEYDOWN => Input::Key(wparam.0 as u16, held()),
        // With Alt: a window without the keyboard gets plain keys this way too.
        WM_SYSKEYDOWN if wparam.0 as u16 == VK_F4.0 && lparam.0 & (1 << 29) != 0 => Input::ShutDown,
        // Alt+Enter, Shift+F10 and the menu key: the rest keep what Windows does with them.
        WM_SYSKEYDOWN if matches!(wparam.0 as u16, 0x0D | 0x79) => {
            Input::Key(wparam.0 as u16, held())
        }
        WM_CHAR => Input::Letter(wparam.0 as u16),
        WM_ACTIVATE => {
            app::input(Input::Active(
                (wparam.0 as u32 & 0xFFFF) != WA_INACTIVE,
                lparam.0,
            ));
            // SAFETY: The default handling gives the window the keyboard.
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        // Opened by the button already; from the keyboard it comes as a key.
        WM_CONTEXTMENU => return LRESULT(0),
        // SAFETY: The message's own data, changed as it allows.
        WM_WINDOWPOSCHANGING => unsafe {
            // A click would lift it over the apps: only `stacking::restack` moves it.
            let position = &mut *(lparam.0 as *mut WINDOWPOS);
            position.flags |= SWP_NOZORDER;
            return LRESULT(0);
        },
        WM_MOUSEACTIVATE => return LRESULT(MA_ACTIVATE as isize),
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut pt = POINT::default();
            // SAFETY: Read-only cursor query & client conversion on this thread's desktop window.
            let over_rename = unsafe {
                GetCursorPos(&mut pt).is_ok()
                    && ScreenToClient(hwnd, &mut pt).as_bool()
                    && app::is_over_rename_field(place, (pt.x, pt.y))
            };
            if over_rename {
                // SAFETY: Standard system I-beam cursor handle.
                if let Ok(ibeam) = unsafe { LoadCursorW(None, IDC_IBEAM) } {
                    unsafe {
                        SetCursor(Some(ibeam));
                    }
                    return LRESULT(1);
                }
            }
            // SAFETY: Standard default cursor handling outside rename field.
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            // SAFETY: Nothing is painted here: what it shows is composed by Windows.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            // It is also how a lost graphics card is told of.
            Input::Paint
        }
        WM_CLOSE => return LRESULT(0),
        // SAFETY: The default handling, with this call's own arguments.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    };
    app::input(input);
    LRESULT(0)
}

unsafe extern "system" fn hub_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let input = match message {
        WM_APP_NEWS => Input::News,
        WM_APP_FRAME => Input::Frame,
        WM_APP_JOBS => {
            app::run_jobs();
            return LRESULT(0);
        }
        WM_TIMER => Input::Timer(wparam.0),
        WM_DISPLAYCHANGE => Input::DisplaysChanged,
        WM_SETTINGCHANGE => Input::SettingsChanged,
        WM_DEVICECHANGE => Input::DevicesChanged,
        WM_TIMECHANGE => Input::ClockChanged,
        WM_ENDSESSION if wparam.0 != 0 => Input::Quit,
        WM_CLOSE => Input::Quit,
        _ if message == explorer_started() => Input::ExplorerStarted,
        // SAFETY: The default handling, with this call's own arguments.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    };
    app::input(input);
    LRESULT(0)
}

/// The message Explorer sends to every window when it starts (again).
fn explorer_started() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: Registers a name, the same for everybody.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}
