use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use shell_core::{
    DockPosition, DockTheme, DockThemeMode, Language, MAX_DOCK_MENU_WINDOWS, PinnedStack,
    ScreenRect, StackDisplayAs, StackSortBy, StackViewMode, TileAction, TopBarItemId, WindowId,
    format_dock_window_label, ui_strings,
};
use shell_ports::PortError;
use shell_ui::DRAG_THRESHOLD_PX;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, ExtCreateRegion,
    GetDC, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, OffsetRgn,
    RDH_RECTANGLES, RGNDATA, RGNDATAHEADER, ReleaseDC, ScreenToClient, SelectObject, SetWindowRgn,
    ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, GetAsyncKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow,
    DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, KillTimer, LWA_ALPHA,
    LoadCursorW, MA_ACTIVATE, MA_NOACTIVATE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterShellHookWindow, RegisterWindowMessageW, SPI_SETDESKPATTERN, SPI_SETDESKWALLPAPER,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
    WINDOW_EX_STYLE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_NULL, WM_PAINT,
    WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE,
    WM_TIMER, WNDCLASSEXW, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::appbar::{AppBarNotice, WM_APP_APPBAR_CALLBACK};
use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::display_clock::Refreshes;
use crate::dock_capture::CaptureSource;
use crate::dock_drop::DockDropTargetGuard;
use crate::dock_glass::{GpuDockGlass, GpuDockOverlay};
use crate::glass_menu::{
    GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, WM_APP_DISMISS_POPUP,
    show_glass_context_menu_with_capture,
};
use crate::glass_panels::{PanelOutcome, show_stack_panel};
use crate::hotkey::{EMERGENCY_HOTKEY_ID, SPOTLIGHT_HOTKEY_ID};
use crate::icons::WM_APP_ICON_READY;
use crate::system_shortcuts::{
    WM_APP_ACTIVITY_KEY, WM_APP_CALCULATOR_KEY, WM_APP_CLIPBOARD_KEY, WM_APP_EMOJI_KEY,
    WM_APP_FINDER_KEY, WM_APP_LAUNCHER_KEY, WM_APP_MISSION_KEY,
};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_controller::{
    TopBarEffect, TopBarModalJob, WM_APP_MENUBAR_SET_ACTIVE, WM_APP_MENUBAR_SET_THEME,
    decode_theme_mode, decode_top_bar_item,
};
use crate::menu_bar_window::{
    MENUBAR_EV_APPBAR_POSCHANGED, MENUBAR_EV_CLICK, MENUBAR_EV_LEAVE, MENUBAR_EV_LIVE_FRAME,
    MENUBAR_EV_MOVE, MENUBAR_EV_TICK, WM_APP_MENUBAR_EVENT,
};
use crate::recycle_bin::{WM_APP_TRASH_NOTIFY, WM_APP_TRASH_READY};
use crate::system_status::WM_APP_STATUS_READY;
use crate::tiling::tile_action_from_hotkey_id;
use crate::tracker::{
    WM_APP_WINDOW_MOVESIZE_END, WM_APP_WINDOW_MOVESIZE_START, WM_APP_WINDOW_SHOWN,
    WM_APP_WINDOWS_READY, app_to_return_to,
};

/// The class of both of a Dock's windows: the one it is drawn in and the one it is pressed in.
pub(crate) const DOCK_CLASS: windows::core::PCWSTR = w!("MakoShellDockWindow");

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_ANIM_VSYNC: u32 = 0x8000 + 31;
pub const WM_APP_DOCK_IPC: u32 = 0x8000 + 32;
const HEARTBEAT_TIMER_ID: usize = 2;
const CLOCK_TIMER_ID: usize = 3;
const MENUBAR_STATUS_TIMER_ID: usize = 4;
/// One-shot timer for the Dock's hide rule (`LayeredDockWindow::wake_in`).
const VISIBILITY_TIMER_ID: usize = 5;

/// Thread-safe handle allowing background IPC threads to wake the Dock UI loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockWakeHandle(pub(crate) isize);

impl DockWakeHandle {
    pub fn wake(self) {
        if self.0 != 0 {
            let hwnd = HWND(self.0 as *mut std::ffi::c_void);
            // SAFETY: `PostMessageW` is thread-safe and delivers `WM_APP_DOCK_IPC` asynchronously.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_DOCK_IPC, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// High-level events dispatched by the Win32 layered Dock window.
#[derive(Debug, Clone)]
pub enum DockWindowEvent {
    MouseMove(f32, f32),
    MouseLeave,
    /// The left button went down on an icon (canvas-local point): it is drawn held down.
    LeftPress(f32, f32),
    /// The press that `LeftPress` started ended, released or cancelled. Comes before any
    /// `LeftClick` it produces.
    LeftRelease,
    LeftClick(f32, f32),
    /// The pressed icon crossed the drag threshold (`origin` is the press point, `(x, y)` is live).
    DragStart {
        origin_x: f32,
        origin_y: f32,
        x: f32,
        y: f32,
    },
    /// Pointer moved to canvas-local `(x, y)` while dragging an icon.
    DragMove(f32, f32),
    /// Left button released after dragging an icon: commit the reorder/pin/unpin.
    DragEnd,
    /// Active drag was cancelled (Escape, right-click, or lost mouse capture).
    DragCancel,
    /// Windows Recycle Bin shell notification arrived (`SHChangeNotifyRegister` or action done).
    TrashNotify,
    /// Off-thread Recycle Bin query finished with an updated `TrashStatus`.
    TrashReady,
    /// An external OLE file drag is hovering over the Dock at canvas-local `(local_x, local_y)`.
    ExternalDragOver {
        local_x: f32,
        local_y: f32,
        has_files: bool,
        has_dirs: bool,
    },
    /// An external OLE file drag left the Dock without dropping.
    ExternalDragLeave,
    /// External files were dropped onto the Dock at canvas-local `(local_x, local_y)`.
    ExternalFilesDropped {
        local_x: f32,
        local_y: f32,
        paths: Vec<PathBuf>,
        copy: bool,
    },
    /// Off-thread Stack composite preview icon finished rendering.
    StackIconReady,
    /// Native Windows folder picker returned a folder to pin as a Stack.
    StackFolderPicked,
    /// Files were moved/copied into a Stack folder so its preview can refresh.
    StackChanged,
    /// Modal Liquid Glass Stack popover finished with an outcome (and optional live view change).
    StackPanelFinished {
        stack_id: String,
        outcome: PanelOutcome,
        view_mode_changed: Option<StackViewMode>,
    },
    RightClick {
        local_x: f32,
        local_y: f32,
        screen_x: i32,
        screen_y: i32,
    },
    ContextMenuSelected(ContextMenuAction),
    AnimationTick,
    LiveFrameReady,
    HeartbeatTick,
    /// A delay of the Dock's hide rule ran out (`LayeredDockWindow::wake_in`).
    VisibilityWake,
    WindowsReady,
    IconsReady,
    WindowMoveSizeStart(isize),
    WindowMoveSizeEnd(isize),
    WindowShown(isize),
    IpcWake,
    SystemThemeChanged,
    DisplayOrWallpaperChanged,
    /// Windows told the Dock's appbar something (`appbar.rs`).
    AppBar(AppBarNotice),
    /// Explorer (re)started its taskbar (`TaskbarCreated`): it shows the taskbar again and has
    /// forgotten every appbar. Also broadcast when the primary monitor's scale changes.
    ExplorerRestarted,
    /// The pointer came onto (`true`) or left the edge strip a hidden Dock comes back from
    /// (`dock_edge::EdgeTrigger`).
    EdgeHover(bool),
    /// Windows moved, appeared, went or came forward: what covers the Dock, or whether an app
    /// is full screen, may have changed (`dock_edge::CoverWatch`).
    WindowsMoved,
    /// A background top-level window requested user attention (`HSHELL_FLASH` / `FLASHW`).
    WindowAttention(WindowId),
    EmergencyExitHotkey,
    SpotlightHotkey,
    /// A lone tap of the Windows key (`system_shortcuts::SystemShortcuts`).
    LauncherKey,
    /// `Win+E` intercepted to open Mako Finder (`system_shortcuts::SystemShortcuts`).
    FinderKey,
    /// `Ctrl+Shift+Esc` intercepted to open Mako Activity Monitor (`system_shortcuts::SystemShortcuts`).
    ActivityKey,
    /// Keyboard Calculator key (`VK_LAUNCH_APP2`) intercepted to open Mako Calculator.
    CalculatorKey,
    /// `Win+Tab` intercepted to open Mission Control (`system_shortcuts::SystemShortcuts`).
    MissionKey,
    /// `Win+.` intercepted to open the emojis (`system_shortcuts::SystemShortcuts`).
    EmojiKey,
    /// `Win+V` intercepted to open the clipboard history (`system_shortcuts::SystemShortcuts`).
    ClipboardKey,
    /// Global `Ctrl+Alt+...` window tiling shortcut triggered via `WM_HOTKEY`.
    TilingHotkey(TileAction),
    ClockMinuteTick,
    MenuBarStatusTick,
    SystemStatusReady,
    MenuBarMouseMove {
        monitor_idx: usize,
        local_x: f32,
        local_y: f32,
    },
    MenuBarMouseLeave {
        monitor_idx: usize,
    },
    MenuBarClick {
        monitor_idx: usize,
        local_x: f32,
        local_y: f32,
    },
    MenuBarRightClick {
        monitor_idx: usize,
        local_x: f32,
        local_y: f32,
    },
    /// The display of a menu bar that keeps its own pace refreshed while the bar moves.
    MenuBarTick {
        monitor_idx: usize,
    },
    MenuBarLiveFrame {
        monitor_idx: usize,
    },
    MenuBarAppBarPosChanged {
        monitor_idx: usize,
    },
    MenuBarSetActive {
        monitor_idx: usize,
        active: Option<TopBarItemId>,
    },
    /// Control Center's Appearance switch picked `mode`; the panel stays open.
    MenuBarSetTheme {
        mode: DockThemeMode,
    },
    /// System Tray popover or pinned bar menu updated `pinned_tray_items` / live snapshot.
    MenuBarTraySync,
    /// `AsyncTrayRefresher` finished an off-thread tray discovery pass.
    TrayReady,
    CloseRequested,
}

/// `TaskbarCreated`, broadcast to every top-level window when Explorer's taskbar starts.
pub(crate) fn taskbar_created_message() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: Registers (or looks up) a system-wide message name; no pointers are kept.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// `SHELLHOOK`, delivered to windows registered with `RegisterShellHookWindow` (`HSHELL_FLASH`).
pub(crate) fn shell_hook_message() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: Registers (or looks up) a system-wide message name; no pointers are kept.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) })
}

/// `HSHELL_FLASH` (`HSHELL_REDRAW | HSHELL_HIGHBIT`): a top-level window flashed for attention.
const HSHELL_FLASH: usize = 0x8006;

/// One open window entry shown at the top of an app's Dock right-click context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuWindowEntry {
    pub id: WindowId,
    pub title: String,
    pub app_name: String,
    pub is_focused: bool,
    pub is_minimized: bool,
}

/// Action chosen by the user in the native Win32 Dock right-click context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuAction {
    /// Opens the launcher out of this Dock.
    OpenLauncher,
    FocusWindow(WindowId),
    MinimizeWindow(WindowId),
    ShowAllWindows,
    MinimizeAllWindows,
    CloseAllWindows,
    OpenItem,
    PinItem,
    UnpinItem,
    RemoveRecent,
    CloseWindow,
    /// Brings a minimized window back out of its tile.
    RestoreWindow(WindowId),
    /// Closes the window in a tile.
    CloseOneWindow(WindowId),
    OpenTrash,
    EmptyTrash,
    StackSort(StackSortBy),
    StackDisplay(StackDisplayAs),
    StackView(StackViewMode),
    StackOpenInFinder,
    StackRemove,
    AddFolderToDock,
    /// Opens the app of a site at one of the site's own shortcuts.
    SiteShortcut(usize),
    /// Gives the app another icon, chosen with Windows' file picker.
    ChangeIcon,
    /// Gives the app its own icon back.
    RestoreIcon,
    ToggleTheme,
    OpenSettings,
    ToggleReplaceTaskbar,
    ToggleAutostart,
    ExitShell,
}

/// Current state passed to `show_context_menu` for checkmarks and item actions.
#[derive(Debug, Clone, Default)]
pub struct ContextMenuState {
    pub item_state: Option<(bool, bool)>,
    /// `true` when right-clicked on a non-running recent app slot in the Recents section.
    pub item_is_recent: bool,
    /// Open windows belonging to the right-clicked app (empty for non-running or non-app targets).
    pub item_windows: Vec<ContextMenuWindowEntry>,
    /// `Some(is_full)` when right-clicked on the Dock's Trash icon.
    pub trash_state: Option<bool>,
    /// `Some(stack)` when right-clicked on a pinned Stack utility icon.
    pub stack_state: Option<PinnedStack>,
    /// `Some(window)` when right-clicked on a minimized window's tile.
    pub minimized_window: Option<WindowId>,
    /// The shortcuts of the site the right-clicked app was made of (`site_apps`).
    pub item_shortcuts: Vec<String>,
    /// Whether the right-clicked app has an icon given to it (`custom_icons`).
    pub item_has_custom_icon: bool,
    pub replace_taskbar: bool,
    pub autostart_enabled: bool,
    pub lang: Language,
}

struct PendingStackPopup {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: DockTheme,
    dpi_scale: f32,
    stack: PinnedStack,
    lang: Language,
    dcomp_ctx: Option<Rc<DCompContext>>,
    capture_source: Option<CaptureSource>,
    asked_at: Instant,
}

struct PendingContextMenu {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: DockTheme,
    dpi_scale: f32,
    state: ContextMenuState,
    dcomp_ctx: Option<Rc<DCompContext>>,
    capture_source: Option<CaptureSource>,
    /// When the right-click asked for it.
    asked_at: Instant,
}

/// How long a Dock menu asked for while a popup was open waits for that popup to close; past
/// this the click is long gone, and a menu appearing then would come out of nowhere.
const CONTEXT_MENU_PATIENCE: Duration = Duration::from_millis(1500);

/// Whether a Dock menu asked for at `asked_at` still opens `now`.
fn context_menu_still_wanted(asked_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(asked_at) < CONTEXT_MENU_PATIENCE
}

/// Callback interface implemented by `shell-bin` to drive the Win32 Dock window safely.
pub trait DockWindowHandler {
    fn hit_test_interactive(&self, local_x: f32, local_y: f32) -> bool;
    /// Returns the app-icon identity under a point, if any. A left press and release over the
    /// same identity constitutes a click.
    fn click_target(&self, _local_x: f32, _local_y: f32) -> Option<u64> {
        None
    }
    /// Whether a left press at this point should activate the Dock's input window. Windows only
    /// lets the foreground process hand the foreground on, so a press that will launch or focus
    /// an app makes the Dock foreground first; a press on the already active app (which then
    /// minimizes it) or on empty space must not.
    fn activates_on_press(&self, _local_x: f32, _local_y: f32) -> bool {
        false
    }
    /// Whether the target under `(local_x, local_y)` can be dragged to reorder (apps: yes;
    /// anchored utilities like Trash: no).
    fn can_drag_target(&self, _local_x: f32, _local_y: f32) -> bool {
        true
    }
    /// Whether an external OLE drag carrying files (`has_files`) / folders (`has_dirs`) can drop at
    /// `(local_x, local_y)`.
    fn accepts_external_drop(
        &self,
        _local_x: f32,
        _local_y: f32,
        _has_files: bool,
        _has_dirs: bool,
    ) -> bool {
        false
    }
    fn on_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent);
    /// Extracts a self-contained modal top-bar job to execute OUTSIDE `RefCell` borrow.
    fn take_top_bar_modal(&mut self, _window: &mut LayeredDockWindow) -> Option<TopBarModalJob> {
        None
    }
    /// Applies the `TopBarEffect` returned after `TopBarModalJob::run()` completes.
    fn finish_top_bar_modal(&mut self, _window: &mut LayeredDockWindow, _effect: TopBarEffect) {}
}

/// Reusable 32-bit top-down DIBSection backing `UpdateLayeredWindow` (zero per-frame allocs).
struct LayeredDib {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl LayeredDib {
    fn new(width: u32, height: u32) -> Result<Self, PortError> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a memory DC compatible with the screen.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err(PortError::OsError {
                op: "CreateCompatibleDC",
                message: "returned null HDC".to_string(),
            });
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // Top-down scanlines.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a 32-bit BGRA DIB section owned until `DeleteObject` in `Drop`.
        let bitmap =
            unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) }
                .map_err(|e| {
                    // SAFETY: Clean up `mem_dc` before returning error.
                    let _ = unsafe { DeleteDC(mem_dc) };
                    PortError::OsError {
                        op: "CreateDIBSection",
                        message: e.to_string(),
                    }
                })?;

        if raw_bits.is_null() {
            // SAFETY: Clean up created handles on unexpected null bits pointer.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(PortError::OsError {
                op: "CreateDIBSection",
                message: "returned null pixel pointer".to_string(),
            });
        }

        // SAFETY: Selects our newly allocated DIB into `mem_dc`; restored in `Drop`.
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };

        Ok(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: raw_bits.cast::<u32>(),
            width: w,
            height: h,
        })
    }

    fn copy_pixels(&mut self, src: &[u32]) {
        let len = (self.width as usize) * (self.height as usize);
        debug_assert!(src.len() >= len);
        // SAFETY: `self.bits` points to `self.width * self.height` valid `u32` pixels in the DIB.
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        dst.copy_from_slice(&src[..len]);
    }
}

impl Drop for LayeredDib {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object and destroys our DIB + memory DC.
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

struct VsyncPacerState {
    /// `(animating, stop)` guarded by condvar for 0.00% idle CPU when springs are settled.
    state: Mutex<(bool, bool)>,
    cv: Condvar,
    pending: AtomicBool,
    ticked: Mutex<Option<TickClock>>,
}

/// When the last tick was posted, for the frame log to tell a late clock from a busy thread.
#[derive(Debug, Clone, Copy)]
pub struct TickClock {
    pub posted: Instant,
    /// The longest the clock took to come round since the tick before it.
    pub refresh_gap: Duration,
}

/// Posts a message at each refresh of a window's own display (`display_clock::Refreshes`:
/// 60/120/144/240 Hz) for hover/magnification/scroll springs instead of Win32 `SetTimer` (which
/// Windows clamps to 10 ms!).
pub(crate) struct DwmVsyncPacer {
    shared: Arc<VsyncPacerState>,
}

impl DwmVsyncPacer {
    /// Posts `msg` with `wparam` to `hwnd`, at the pace of `display` (an `HMONITOR`), or of the
    /// display `hwnd` is on.
    pub(crate) fn new(hwnd: HWND, msg: u32, wparam: usize, display: Option<isize>) -> Self {
        let shared = Arc::new(VsyncPacerState {
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
            pending: AtomicBool::new(false),
            ticked: Mutex::new(None),
        });
        let bg = Arc::clone(&shared);
        let hwnd_raw = hwnd.0 as isize;
        let worker = std::thread::Builder::new()
            .name("mako-dwm-vsync".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                // SAFETY: Slightly elevate VSync wakeup priority; thread is parked at 0% CPU when idle.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                let mut refreshes = Refreshes::default();
                let mut following = false;
                let mut refreshed = Instant::now();
                let mut refresh_gap = Duration::ZERO;
                loop {
                    {
                        let Ok(mut guard) = bg.state.lock() else {
                            break;
                        };
                        while !guard.0 && !guard.1 {
                            following = false;
                            guard = match bg.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.1 {
                            break;
                        }
                    }

                    if !std::mem::replace(&mut following, true) {
                        // The display may have changed since the last animation.
                        refreshes.follow(display.unwrap_or_else(|| {
                            let hwnd = HWND(hwnd_raw as *mut c_void);
                            // SAFETY: Plain lookup; the nearest display is always a valid one.
                            unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize
                        }));
                        refreshed = Instant::now();
                        refresh_gap = Duration::ZERO;
                    }
                    refreshes.wait();
                    let now = Instant::now();
                    refresh_gap = refresh_gap.max(now - refreshed);
                    refreshed = now;

                    let still_active = bg.state.lock().is_ok_and(|g| g.0 && !g.1);
                    if !still_active {
                        continue;
                    }

                    if bg
                        .pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if let Ok(mut ticked) = bg.ticked.lock() {
                            *ticked = Some(TickClock { posted: now, refresh_gap });
                        }
                        refresh_gap = Duration::ZERO;
                        let h = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Posts coalesced VSync animation tick to our own window.
                        if unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(0)) }.is_err()
                        {
                            bg.pending.store(false, Ordering::Release);
                        }
                    }
                }
            })
            .ok();
        // Never joined: it ends at the refresh after `stop`, which a display being turned off
        // may take its time to give.
        drop(worker);
        Self { shared }
    }

    pub(crate) fn set_active(&self, active: bool) {
        if let Ok(mut g) = self.shared.state.lock()
            && g.0 != active
        {
            g.0 = active;
            if active {
                self.shared.pending.store(false, Ordering::Release);
                self.shared.cv.notify_one();
            }
        }
    }

    pub(crate) fn clear_pending(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }

    pub(crate) fn last_tick(&self) -> Option<TickClock> {
        self.shared.ticked.lock().ok().and_then(|ticked| *ticked)
    }
}

impl Drop for DwmVsyncPacer {
    fn drop(&mut self) {
        if let Ok(mut g) = self.shared.state.lock() {
            g.0 = false;
            g.1 = true;
            self.shared.cv.notify_one();
        }
    }
}

const REGION_HEADER_WORDS: usize = size_of::<RGNDATAHEADER>() / size_of::<i32>();

/// The native input region tracks the rendered pill and icon silhouettes.
struct DockHitRegion {
    pending: Vec<i32>,
    installed: Vec<i32>,
    offset: (i32, i32),
}

impl DockHitRegion {
    fn new(height: i32) -> Self {
        let capacity = REGION_HEADER_WORDS + 64 * height.max(1) as usize;
        Self {
            pending: Vec::with_capacity(capacity),
            installed: Vec::with_capacity(capacity),
            offset: (0, 0),
        }
    }

    fn prepare(&mut self, canvas: ScreenRect, glass_mask: &[u32], foreground: &[u32]) {
        self.pending.clear();
        let (w, h) = (canvas.width.max(0) as usize, canvas.height.max(0) as usize);
        let Some(total) = w.checked_mul(h).filter(|&n| n > 0 && n <= foreground.len()) else {
            return;
        };
        let Some(mask) = glass_mask.get(..total) else {
            return;
        };
        self.pending.resize(REGION_HEADER_WORDS, 0);
        let (mut left, mut top, mut right, mut bottom) = (canvas.width, canvas.height, 0, 0);
        for (y, (glass, overlay)) in mask
            .chunks_exact(w)
            .zip(foreground[..total].chunks_exact(w))
            .enumerate()
        {
            // Outside the mask, only substantial icon coverage accepts clicks. Shadows pass through.
            let inside = |x: usize| glass[x] >> 24 >= 128 || overlay[x] >> 24 >= 192;
            let mut x = 0;
            while x < w {
                if !inside(x) {
                    x += 1;
                    continue;
                }
                let start = x as i32;
                x += 1;
                while x < w && inside(x) {
                    x += 1;
                }
                let (end, row) = (x as i32, y as i32);
                self.pending.extend_from_slice(&[start, row, end, row + 1]);
                left = left.min(start);
                top = top.min(row);
                right = right.max(end);
                bottom = row + 1;
            }
        }
        let rect_words = self.pending.len() - REGION_HEADER_WORDS;
        if rect_words == 0 {
            self.pending.clear();
            return;
        }
        self.pending[..REGION_HEADER_WORDS].copy_from_slice(&[
            size_of::<RGNDATAHEADER>() as i32,
            RDH_RECTANGLES as i32,
            (rect_words / 4) as i32,
            (rect_words * size_of::<i32>()) as i32,
            left,
            top,
            right,
            bottom,
        ]);
    }

    /// Analytically builds the exact continuous squircle pill + extra rects hit region
    /// without scanning any CPU framebuffer pixels (~3 microseconds).
    fn prepare_analytical(
        &mut self,
        canvas: ScreenRect,
        pill: [f32; 4],
        radius: f32,
        extra_rects: &[[f32; 4]],
    ) {
        self.pending.clear();
        let (w, h) = (canvas.width.max(0), canvas.height.max(0));
        if w == 0 || h == 0 {
            return;
        }
        self.pending.resize(REGION_HEADER_WORDS, 0);

        let [px, py, pw, ph] = pill;
        let hx = (pw * 0.5).max(0.0);
        let hy = (ph * 0.5).max(0.0);
        let cx = px + hx;
        let cy = py + hy;
        let r = radius.clamp(0.0, hx.min(hy));

        let mut spans: Vec<(i32, i32)> = Vec::with_capacity(extra_rects.len() + 2);
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);

        for y in 0..h {
            spans.clear();
            let fy = y as f32 + 0.5;
            let dy = (fy - cy).abs();
            if dy <= hy {
                let half_span = tidal_glass::math::continuous_corner_half_span(hx, hy, r, dy);
                let x0 = (cx - half_span).floor().clamp(0.0, w as f32) as i32;
                let x1 = (cx + half_span).ceil().clamp(0.0, w as f32) as i32;
                if x0 < x1 {
                    spans.push((x0, x1));
                }
            }
            for &[rx, ry, rw, rh] in extra_rects {
                if fy >= ry && fy <= ry + rh {
                    let x0 = rx.floor().clamp(0.0, w as f32) as i32;
                    let x1 = (rx + rw).ceil().clamp(0.0, w as f32) as i32;
                    if x0 < x1 {
                        spans.push((x0, x1));
                    }
                }
            }
            if spans.is_empty() {
                continue;
            }
            spans.sort_unstable_by_key(|&(a, _)| a);
            let mut cur = spans[0];
            for &(s0, s1) in &spans[1..] {
                if s0 <= cur.1 {
                    cur.1 = cur.1.max(s1);
                } else {
                    self.pending.extend_from_slice(&[cur.0, y, cur.1, y + 1]);
                    left = left.min(cur.0);
                    top = top.min(y);
                    right = right.max(cur.1);
                    cur = (s0, s1);
                }
            }
            self.pending.extend_from_slice(&[cur.0, y, cur.1, y + 1]);
            left = left.min(cur.0);
            top = top.min(y);
            right = right.max(cur.1);
            bottom = y + 1;
        }

        let rect_words = self.pending.len() - REGION_HEADER_WORDS;
        if rect_words == 0 {
            self.pending.clear();
            return;
        }
        self.pending[..REGION_HEADER_WORDS].copy_from_slice(&[
            size_of::<RGNDATAHEADER>() as i32,
            RDH_RECTANGLES as i32,
            (rect_words / 4) as i32,
            (rect_words * size_of::<i32>()) as i32,
            left,
            top,
            right,
            bottom,
        ]);
    }

    fn install(&mut self, input: HWND, offset: (i32, i32)) -> bool {
        if self.pending == self.installed && self.offset == offset {
            return true;
        }
        // SAFETY: The aligned buffer contains a RGNDATAHEADER followed by sorted RECTs.
        let region = unsafe {
            ExtCreateRegion(
                None,
                size_of_val(self.pending.as_slice()) as u32,
                self.pending.as_ptr().cast::<RGNDATA>(),
            )
        };
        if region.is_invalid() {
            return false;
        }
        // SAFETY: The caller owns the region until a successful SetWindowRgn transfers it.
        if unsafe {
            OffsetRgn(region, offset.0, offset.1).0 == 0
                || SetWindowRgn(input, Some(region), false) == 0
        } {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(region.0));
            }
            return false;
        }
        self.installed.clone_from(&self.pending);
        self.offset = offset;
        true
    }
}

/// The app that was in the foreground before an icon press activated the Dock's input window.
///
/// Used only to give the foreground straight back when the gesture produced nothing (cancelled
/// press, missing target, failed launch). It acts only while the Dock input still owns the
/// foreground, so it can never take focus away from an app the user or a launch activated.
#[derive(Clone, Copy, Debug, Default)]
pub struct FocusReturn {
    input: isize,
    previous: isize,
}

impl FocusReturn {
    pub fn restore(self) {
        if self.previous == 0 {
            return;
        }
        // SAFETY: Read-only foreground query; `SetForegroundWindow` on a stale HWND just fails.
        unsafe {
            if GetForegroundWindow().0 as isize == self.input {
                let _ = SetForegroundWindow(HWND(self.previous as *mut c_void));
            }
        }
    }
}

/// Result of a left-button release over the Dock's input window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClickOutcome {
    /// Dispatch a Dock click to the handler.
    Emit,
    /// Not a click (pressed on one target and released on another, or capture was lost).
    Ignore,
}

fn dock_click_outcome(
    press_target: Option<u64>,
    release_target: Option<u64>,
    synthetic: bool,
    was_dragging: bool,
) -> ClickOutcome {
    if was_dragging {
        return ClickOutcome::Ignore;
    }
    match (press_target, release_target) {
        (Some(press), Some(release)) if press == release => ClickOutcome::Emit,
        // A posted click without a press (tests) still acts on the release target.
        (None, Some(_)) if synthetic => ClickOutcome::Emit,
        _ => ClickOutcome::Ignore,
    }
}

#[inline]
fn drag_threshold_exceeded(origin: (f32, f32), current: (f32, f32)) -> bool {
    (current.0 - origin.0).hypot(current.1 - origin.1) >= DRAG_THRESHOLD_PX
}

/// The menu or panel open from the Dock's thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupOpen {
    None,
    /// A menu of the Dock, a Stack, or the launcher.
    OfTheDock,
    /// Of the menu bar, or opened with a key where one is looking.
    Elsewhere,
}

/// The visual window is disabled for input. A separate, invisible HWND accepts hits inside its region.
pub struct LayeredDockWindow {
    hwnd: HWND,
    input_hwnd: HWND,
    shell_hook_registered: bool,
    hit_region: DockHitRegion,
    dcomp_ctx: Option<Rc<DCompContext>>,
    dcomp_surface: Option<DCompWindowSurface>,
    gpu_glass: Option<Box<GpuDockGlass>>,
    gpu_glass_error: Option<String>,
    last_visual_rect: ScreenRect,
    last_input_rect: ScreenRect,
    dib: Option<LayeredDib>,
    vsync_pacer: DwmVsyncPacer,
    scene_animating: bool,
    saved_thread_priority: Option<i32>,
    tracking_mouse_leave: bool,
    pending_context_menu: Option<PendingContextMenu>,
    pending_stack_popup: Option<PendingStackPopup>,
    active_stack_popup_id: Option<String>,
    menu_theme_update: Option<Rc<RefCell<Option<DockTheme>>>>,
    popup: PopupOpen,
    pending_top_bar_modal: bool,
    press_target: Option<u64>,
    press_origin: Option<(f32, f32)>,
    drag_active: bool,
    suppress_rbutton_up: bool,
    mouse_down: bool,
    focus_return: FocusReturn,
    /// Slid away by auto-hide: off the screen, and presenting does not show it again.
    hidden: bool,
    /// OLE `IDropTarget` guard registered on `input_hwnd` (revoked before window teardown).
    drop_target: Option<DockDropTargetGuard>,
}

impl LayeredDockWindow {
    pub fn create(initial_rect: ScreenRect) -> Result<Self, PortError> {
        // SAFETY: Fetches current module handle (`HINSTANCE`).
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| PortError::OsError {
            op: "GetModuleHandleW",
            message: e.to_string(),
        })?;

        // SAFETY: Loads the standard system arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let class_name = DOCK_CLASS;

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(dock_wnd_proc),
            hInstance: hmodule.into(),
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };

        // SAFETY: Registers window class once (if already registered, `RegisterClassExW` returns 0 which is fine).
        unsafe {
            RegisterClassExW(&wc);
        }

        // The visual window never activates. The invisible input window activates only on a
        // press that will launch or focus an app (see `activates_on_press`): Windows lets only
        // the foreground process pass the foreground on, and without it the clicked app opens
        // behind the active window or just flashes its taskbar button.
        let visual_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let input_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let create_window = |base: WINDOW_EX_STYLE, style, title, window_style| {
            // SAFETY: Creates an owned top-level window on the Dock UI thread.
            unsafe {
                CreateWindowExW(
                    base | style,
                    class_name,
                    title,
                    window_style,
                    initial_rect.x,
                    initial_rect.y,
                    initial_rect.width.max(1),
                    initial_rect.height.max(1),
                    None,
                    None,
                    Some(hmodule.into()),
                    None,
                )
            }
            .map_err(|e| PortError::OsError {
                op: "CreateWindowExW",
                message: e.to_string(),
            })
        };

        let input_hwnd = create_window(
            input_style,
            WS_EX_NOREDIRECTIONBITMAP,
            w!("Mako Shell Dock Input"),
            WS_POPUP,
        )?;

        let dcomp_ctx = DCompContext::for_dock(initial_rect).map(Rc::new);
        let mut gpu_glass = None;
        let mut gpu_glass_error = None;
        let mut dcomp_surface = None;
        let mut visual = None;
        if let Some(ctx) = &dcomp_ctx {
            let hwnd = match create_window(
                visual_style,
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("Mako Shell Dock"),
                WS_POPUP | WS_DISABLED,
            ) {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    // SAFETY: Clean up `input_hwnd` if visual window creation fails.
                    unsafe {
                        let _ = DestroyWindow(input_hwnd);
                    }
                    return Err(error);
                }
            };
            // SAFETY: Initializes the layered canvas before showing it. Pairing WS_EX_LAYERED
            // and WS_EX_TRANSPARENT lets Windows route clicks through this top-level window.
            match unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) } {
                Ok(()) => match GpuDockGlass::new(ctx, hwnd, input_hwnd, initial_rect) {
                    Ok(glass) => gpu_glass = Some(Box::new(glass)),
                    Err(error) => {
                        gpu_glass_error = Some(error.to_string());
                        dcomp_surface = ctx.create_surface(
                            hwnd,
                            initial_rect.width.max(1) as u32,
                            initial_rect.height.max(1) as u32,
                            false,
                        );
                    }
                },
                Err(error) => gpu_glass_error = Some(error.to_string()),
            }
            if gpu_glass.is_some() || dcomp_surface.is_some() {
                visual = Some(hwnd);
            } else {
                // SAFETY: This window has no presenter attached.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        } else {
            gpu_glass_error = Some("D3D11 is unavailable".to_owned());
        }

        let hwnd = match visual {
            Some(hwnd) => hwnd,
            None => match create_window(
                visual_style,
                WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("Mako Shell Dock"),
                WS_POPUP | WS_DISABLED,
            ) {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    // SAFETY: Clean up `input_hwnd` if fallback visual window creation fails.
                    unsafe {
                        let _ = DestroyWindow(input_hwnd);
                    }
                    return Err(error);
                }
            },
        };

        // SAFETY: Both top-level HWNDs are owned by this UI thread.
        unsafe {
            let disable_transitions: i32 = 1;
            for window in [hwnd, input_hwnd] {
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&disable_transitions as *const i32).cast::<c_void>(),
                    size_of::<i32>() as u32,
                );
            }
        }

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // Low-frequency 100ms watchdog heartbeat timer (detects UI freezes >= 250ms).
            let _ = SetTimer(Some(hwnd), HEARTBEAT_TIMER_ID, 100, None);
        }

        let vsync_pacer = DwmVsyncPacer::new(hwnd, WM_APP_ANIM_VSYNC, 0, None);
        let drop_target = DockDropTargetGuard::register(input_hwnd, hwnd);

        // SAFETY: Receives `SHELLHOOK` (`HSHELL_FLASH`) notifications for flashing windows without
        // polling or injecting into other apps; deregistered in `Drop`.
        let shell_hook_registered = unsafe { RegisterShellHookWindow(hwnd).as_bool() };
        Ok(Self {
            hwnd,
            input_hwnd,
            shell_hook_registered,
            hit_region: DockHitRegion::new(initial_rect.height),
            dcomp_ctx,
            dcomp_surface,
            gpu_glass,
            gpu_glass_error,
            last_visual_rect: initial_rect,
            last_input_rect: ScreenRect::new(0, 0, 0, 0),
            dib: None,
            vsync_pacer,
            scene_animating: false,
            saved_thread_priority: None,
            tracking_mouse_leave: false,
            pending_context_menu: None,
            pending_stack_popup: None,
            active_stack_popup_id: None,
            menu_theme_update: None,
            popup: PopupOpen::None,
            pending_top_bar_modal: false,
            press_target: None,
            press_origin: None,
            drag_active: false,
            suppress_rbutton_up: false,
            mouse_down: false,
            focus_return: FocusReturn::default(),
            hidden: false,
            drop_target,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// A menu or a panel is open from this thread, or a menu of the Dock is about to be, as the
    /// popup it was asked for over closes.
    pub fn context_menu_open(&self) -> bool {
        self.popup != PopupOpen::None || self.pending_context_menu.is_some()
    }

    /// What is open, or about to be, came out of the Dock, which must not hide under it. What
    /// opens elsewhere, from the menu bar or with a key, is no reason for it to come.
    pub fn popup_of_the_dock(&self) -> bool {
        self.popup == PopupOpen::OfTheDock || self.pending_context_menu.is_some()
    }

    /// A Dock menu was asked for and opens as soon as the popup open now has closed: the Dock
    /// keeps the hover it dropped for it.
    pub fn context_menu_pending(&self) -> bool {
        self.pending_context_menu.is_some()
    }

    /// Takes the Dock off the screen once auto-hide has slid it away, or puts it back before
    /// it slides in. While hidden, presenting a frame does not show it.
    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        if let Some(glass) = &self.gpu_glass {
            glass.set_asleep(hidden);
        }
        // SAFETY: Shows or hides this Dock's own windows without activating them.
        unsafe {
            if hidden {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = ShowWindow(self.input_hwnd, SW_HIDE);
                // The next hit region places (and shows) the input window again.
                self.last_input_rect = ScreenRect::default();
            } else {
                // On top of a window animation already running: a window goes in behind it.
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    /// Calls `then`, on a thread of its own, once the graphics driver was updated or reset and can
    /// be drawn with again. Nothing made before that draws any more. It is told how long that took
    /// to happen.
    pub fn when_graphics_are_lost(&self, then: impl FnOnce(Duration) + Send + 'static) {
        if let Some(ctx) = &self.dcomp_ctx {
            ctx.gpu().when_lost(then);
        }
    }

    pub fn dcomp_ctx(&self) -> Option<&Rc<DCompContext>> {
        self.dcomp_ctx.as_ref()
    }

    pub fn capture_source(&self) -> Option<CaptureSource> {
        self.gpu_glass
            .as_deref()
            .and_then(GpuDockGlass::capture_source)
    }

    pub fn schedule_clock_timer(&self, ms: u32) {
        // SAFETY: Arms exact minute-rollover timer on our own Dock HWND.
        unsafe {
            let _ = SetTimer(Some(self.hwnd), CLOCK_TIMER_ID, ms.max(250), None);
        }
    }

    pub fn set_menubar_status_timer(&self, enabled: bool) {
        // SAFETY: Low-frequency 15-second timer for battery/network status (0% idle CPU).
        unsafe {
            if enabled {
                let _ = SetTimer(Some(self.hwnd), MENUBAR_STATUS_TIMER_ID, 15_000, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), MENUBAR_STATUS_TIMER_ID);
            }
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Sends `DockWindowEvent::VisibilityWake` once, `delay` from now, replacing an earlier
    /// request; `None` cancels it. A plain one-shot timer: nothing runs once it fired.
    pub fn wake_in(&self, delay: Option<std::time::Duration>) {
        // SAFETY: Sets or kills a timer of this Dock's own window.
        unsafe {
            match delay {
                Some(delay) => {
                    let ms = u32::try_from(delay.as_millis()).unwrap_or(u32::MAX).max(1);
                    let _ = SetTimer(Some(self.hwnd), VISIBILITY_TIMER_ID, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), VISIBILITY_TIMER_ID);
                }
            }
        }
    }

    pub fn queue_top_bar_modal(&mut self) {
        self.pending_top_bar_modal = true;
        // Wake `GetMessageW` immediately when queued before or outside a user input event
        // (for example `--welcome` / first-run onboarding at startup).
        if !self.hwnd.is_invalid() {
            // SAFETY: Thread-safe no-op wakeup posted to our own Dock HWND.
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Closes the top-bar panel or menu open now, if there is one, as a click anywhere else
    /// would: at once for something to open in its place, or `animated`, with its own closing
    /// motion, when its item was clicked again. Popups keep no hold on the mouse, so the Dock
    /// and the bar hear such clicks.
    pub fn dismiss_popup(&self, animated: bool) {
        // SAFETY: Reads this thread's active window and posts it a message it may ignore.
        unsafe {
            let active = GetActiveWindow();
            if !active.is_invalid() && active != self.hwnd && active != self.input_hwnd {
                let _ = PostMessageW(
                    Some(active),
                    WM_APP_DISMISS_POPUP,
                    WPARAM(usize::from(animated)),
                    LPARAM(0),
                );
            }
        }
    }

    /// Invisible, never-activating HWND that receives clicks over the Dock's hit region.
    pub fn input_hwnd(&self) -> HWND {
        self.input_hwnd
    }

    /// Puts the Dock back above the apps when Windows let one above it (`z_order`), and tells
    /// whether it had to: shown or slid away, it then comes back over them, never behind.
    pub fn keep_on_top(&self) -> bool {
        // The window that takes the clicks last: it stays over the one that draws.
        let drawn = crate::z_order::keep_on_top(self.hwnd);
        let clicked = crate::z_order::keep_on_top(self.input_hwnd);
        drawn || clicked
    }

    /// Raw HWND of the topmost Dock visual surface (keeps the animation overlay right behind it).
    pub fn dock_hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Hands the foreground back to the pre-press app if this click activated the Dock and then
    /// resolved to nothing.
    pub fn focus_return(&self) -> FocusReturn {
        self.focus_return
    }

    pub fn ipc_wake_handle(&self) -> DockWakeHandle {
        DockWakeHandle(self.hwnd.0 as isize)
    }

    /// Returns `true` when the Dock is presenting via native GPU DirectComposition Flip-Model.
    pub fn is_dcomp_active(&self) -> bool {
        self.dcomp_surface.is_some() || self.gpu_glass.is_some()
    }

    pub fn has_gpu_glass(&self) -> bool {
        self.gpu_glass.is_some()
    }

    pub fn gpu_glass_error(&self) -> Option<&str> {
        self.gpu_glass_error.as_deref()
    }

    /// Draws the Dock; `slid` is how far (px) its pill is below where it rests.
    #[allow(clippy::too_many_arguments)]
    pub fn present_gpu_scene(
        &mut self,
        rect: ScreenRect,
        pill: [f32; 4],
        slid: (f32, f32),
        position: DockPosition,
        radius: f32,
        theme: &DockTheme,
        overlay: &GpuDockOverlay<'_>,
    ) -> Result<(), PortError> {
        self.position_visual(rect);
        let glass = self
            .gpu_glass
            .as_mut()
            .ok_or(PortError::Unsupported("D3D11 Dock glass"))?;
        let result = glass
            .present_scene(rect, pill, slid, position, radius, theme, overlay)
            .map_err(|error| PortError::OsError {
                op: "D3D11 Dock scene",
                message: error.to_string(),
            });
        self.refresh_pacer();
        result
    }

    pub fn present_gpu_backdrop(&mut self) -> Result<(), PortError> {
        let result = self
            .gpu_glass
            .as_mut()
            .map_or(Ok(()), |glass| glass.present_backdrop());
        self.refresh_pacer();
        result.map_err(|error| PortError::OsError {
            op: "D3D11 Dock backdrop",
            message: error.to_string(),
        })
    }

    /// Refreshes the DWM shared backdrop visual after window/tab/Z-order switches so newly
    /// foregrounded or MPO-flipped apps stay live behind the Dock with 0% idle cost.
    pub fn refresh_live_capture(&self) {
        if let Some(glass) = &self.gpu_glass {
            glass.refresh_capture();
        }
    }

    /// Triggers an asynchronous refresh of the monitor's GPU wallpaper texture for the
    /// `DwmVisual` capture backend (no-op for DXGI Duplication).
    pub fn refresh_wallpaper(&self) {
        if let Some(glass) = &self.gpu_glass {
            glass.refresh_wallpaper();
        }
    }

    fn position_visual(&mut self, rect: ScreenRect) {
        if rect != self.last_visual_rect {
            self.last_visual_rect = rect;
            let show = if self.hidden {
                windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(0)
            } else {
                SWP_SHOWWINDOW
            };
            // SAFETY: Updates visual canvas geometry without stealing focus.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    rect.x,
                    rect.y,
                    rect.width.max(1),
                    rect.height.max(1),
                    SWP_NOACTIVATE | show,
                );
            }
        }
    }

    /// Analytically installs the interactive hit region over the Dock canvas without scanning
    /// CPU pixels and without calling `SetWindowPos` unless the canvas rect itself changed.
    pub fn set_interactive_shapes(
        &mut self,
        pill: [f32; 4],
        radius: f32,
        extra_rects: &[[f32; 4]],
    ) {
        let canvas = self.last_visual_rect;
        if canvas.is_empty() || self.hidden {
            return;
        }
        self.hit_region
            .prepare_analytical(canvas, pill, radius, extra_rects);
        if !self.hit_region.pending.is_empty()
            && self.hit_region.install(self.input_hwnd, (0, 0))
            && (canvas == self.last_input_rect
                || unsafe {
                    SetWindowPos(
                        self.input_hwnd,
                        None,
                        canvas.x,
                        canvas.y,
                        canvas.width.max(1),
                        canvas.height.max(1),
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                    )
                }
                .is_ok())
        {
            self.last_input_rect = canvas;
            return;
        }
        if !self.last_input_rect.is_empty() {
            // SAFETY: Hide the input HWND if no valid hit region can be installed.
            unsafe {
                let _ = ShowWindow(self.input_hwnd, SW_HIDE);
            }
            self.last_input_rect = ScreenRect::default();
        }
    }

    /// Positions the input HWND and installs the shape of the last rendered frame.
    pub fn set_interactive_rect(&mut self, rect: ScreenRect) {
        if self.hidden {
            return;
        }
        let canvas = self.last_visual_rect;
        if !rect.is_empty()
            && let Some(&[left, top, right, bottom]) = self.hit_region.pending.get(4..8)
        {
            let x = rect.x.min(canvas.x + left);
            let y = rect.y.min(canvas.y + top);
            let bounds = ScreenRect::new(
                x,
                y,
                rect.right().max(canvas.x + right) - x,
                rect.bottom().max(canvas.y + bottom) - y,
            );
            let offset = (canvas.x - x, canvas.y - y);
            if self.hit_region.install(self.input_hwnd, offset)
                && (bounds == self.last_input_rect
                    || unsafe {
                        SetWindowPos(
                            self.input_hwnd,
                            None,
                            x,
                            y,
                            bounds.width,
                            bounds.height,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                        )
                    }
                    .is_ok())
            {
                self.last_input_rect = bounds;
                return;
            }
        }
        // SAFETY: Hide the input HWND if no correct region can be installed.
        if !self.last_input_rect.is_empty() {
            unsafe {
                let _ = ShowWindow(self.input_hwnd, SW_HIDE);
            }
            self.last_input_rect = ScreenRect::default();
        }
    }

    /// Commits a premultiplied `0xAARRGGBB` pixel buffer to DWM via native GPU DirectComposition
    /// Flip-Model (or falls back to `UpdateLayeredWindow` if DComp is unavailable).
    pub fn present_flat_scene(
        &mut self,
        rect: ScreenRect,
        mask: &[u32],
        premul_bgra: &[u32],
    ) -> Result<(), PortError> {
        let w = rect.width.max(1) as u32;
        let h = rect.height.max(1) as u32;

        if self.dcomp_surface.is_some() {
            self.position_visual(rect);
        }
        if let Some(ref mut surface) = self.dcomp_surface {
            if surface.present_premul_bgra(premul_bgra, w, h, 0) {
                self.hit_region.prepare(rect, mask, premul_bgra);
                return Ok(());
            }
            return Err(PortError::OsError {
                op: "DCompPresent",
                message: "DirectComposition swapchain present failed".to_string(),
            });
        }

        let first_present = self.dib.is_none();
        let needs_alloc = self
            .dib
            .as_ref()
            .is_none_or(|d| d.width != w || d.height != h);
        if needs_alloc {
            self.dib = Some(LayeredDib::new(w, h)?);
        }

        let dib = self.dib.as_mut().expect("DIB allocated above");
        dib.copy_pixels(premul_bgra);

        let pt_dst = POINT {
            x: rect.x,
            y: rect.y,
        };
        let size = SIZE {
            cx: w as i32,
            cy: h as i32,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        // SAFETY: Acquires screen DC for `UpdateLayeredWindow`, always released immediately after.
        let screen_dc = unsafe { GetDC(None) };
        let res = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                if screen_dc.is_invalid() {
                    None
                } else {
                    Some(screen_dc)
                },
                Some(&pt_dst),
                Some(&size),
                Some(dib.mem_dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        if !screen_dc.is_invalid() {
            // SAFETY: Matches `GetDC(None)` above.
            unsafe {
                let _ = ReleaseDC(None, screen_dc);
            }
        }

        res.map_err(|e| PortError::OsError {
            op: "UpdateLayeredWindow",
            message: e.to_string(),
        })?;
        self.last_visual_rect = rect;
        self.hit_region.prepare(rect, mask, premul_bgra);

        if first_present {
            // SAFETY: Ensures DWM composites the layered Dock window on top without stealing focus.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        Ok(())
    }

    /// Wakes/parks the display's VSync pacer so springs run at exact monitor Hz (120/144 Hz)
    /// while animating and sleep at 0.00% CPU when settled.
    /// The frames of the glass let go since the last call, for the frame log.
    pub fn take_unshown_frames(&mut self) -> u32 {
        self.gpu_glass.as_mut().map_or(0, |glass| glass.take_unshown())
    }

    /// The Dock's last frame that reached the screen, and the refresh it did at.
    pub fn last_shown_frame(&self) -> Option<(u32, u32)> {
        self.gpu_glass.as_ref().and_then(|glass| glass.last_shown())
    }

    /// The tick being handled, as its clock posted it.
    pub fn tick_clock(&self) -> Option<TickClock> {
        self.vsync_pacer.last_tick()
    }

    pub fn set_animating(&mut self, animating: bool) {
        self.scene_animating = animating;
        self.refresh_pacer();
    }

    /// Whether the Dock itself is drawn at each tick, and so takes what is behind it by itself.
    /// Still, as under a pointer at rest while the menu bar moves, it is told of each change: else
    /// its glass kept the app before until the bar was done.
    pub fn set_drawn_each_tick(&self, drawn: bool) {
        if let Some(glass) = &self.gpu_glass {
            glass.set_suppress_live_notify(drawn);
        }
    }

    /// A popup opened or closed on this thread. Its frames are this thread's from here on, so the
    /// priority goes with it: left for the Dock's next event to raise, a panel opened with a key
    /// played its first frames, or all of them, at the priority of any program.
    fn set_popup(&mut self, popup: PopupOpen) {
        self.popup = popup;
        self.refresh_pacer();
    }

    fn refresh_pacer(&mut self) {
        let animating = self.scene_animating
            || self
                .gpu_glass
                .as_ref()
                .is_some_and(|glass| glass.needs_animation());
        self.vsync_pacer.set_active(animating);

        // Centralize UI thread priority boost so Dock animations and context menus never fight
        // over `SetThreadPriority` or leave the Dock elevated at idle.
        let want_boost = self.popup != PopupOpen::None || animating;
        if want_boost && self.saved_thread_priority.is_none() {
            // SAFETY: Queries and boosts this UI thread's priority temporarily while animating.
            unsafe {
                let prev = GetThreadPriority(GetCurrentThread());
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                self.saved_thread_priority = Some(prev);
            }
        } else if !want_boost && let Some(prev) = self.saved_thread_priority.take() {
            // SAFETY: Restores the previous thread priority saved above.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(prev));
            }
        }
    }

    fn move_glass_pointer(&mut self, x: f32, y: f32, pressed: bool) {
        if let Some(glass) = &mut self.gpu_glass {
            glass.point_at(x, y, pressed);
            self.refresh_pacer();
        }
    }

    fn release_glass_pointer(&mut self) {
        if let Some(glass) = &mut self.gpu_glass {
            glass.release_pointer();
            self.refresh_pacer();
        }
    }

    /// Requests a clean exit of the Win32 message loop.
    pub fn request_quit(&self) {
        // SAFETY: Posts `WM_QUIT` to the current thread's message queue.
        unsafe {
            PostQuitMessage(0);
        }
    }

    /// Displays a 120 Hz liquid-animated Tidal Glass context menu floating cleanly above
    /// `(anchor_x, anchor_top_y)` without ever overlapping the Dock or its icons.
    pub fn queue_context_menu(
        &mut self,
        anchor_x: i32,
        anchor_top_y: i32,
        monitor_rect: ScreenRect,
        theme: &DockTheme,
        dpi_scale: f32,
        state: ContextMenuState,
    ) -> bool {
        if self.popup != PopupOpen::None {
            // A top-bar panel is open: it keeps no hold on the mouse, so the Dock heard the
            // click. It closes, as a click anywhere else closes it, and the menu opens once it has
            // (`run_event_loop`).
            self.dismiss_popup(false);
        }
        self.pending_context_menu = Some(PendingContextMenu {
            anchor: (anchor_x, anchor_top_y),
            monitor_rect,
            theme: theme.clone(),
            dpi_scale,
            state,
            dcomp_ctx: self.dcomp_ctx.clone(),
            capture_source: self
                .gpu_glass
                .as_deref()
                .and_then(GpuDockGlass::capture_source),
            asked_at: Instant::now(),
        });
        true
    }

    /// The Dock menu to open now, if a right-click asked for one recently enough.
    fn take_context_menu(&mut self) -> Option<PendingContextMenu> {
        self.pending_context_menu
            .take()
            .filter(|menu| context_menu_still_wanted(menu.asked_at, Instant::now()))
    }

    /// Queues a Liquid Glass Stack popover floating cleanly above `(anchor_x, anchor_top_y)`.
    /// Clicking the already-open Stack dismisses it cleanly instead of re-opening.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_stack_popup(
        &mut self,
        anchor_x: i32,
        anchor_top_y: i32,
        monitor_rect: ScreenRect,
        theme: &DockTheme,
        dpi_scale: f32,
        stack: PinnedStack,
        lang: Language,
    ) -> bool {
        if self.popup != PopupOpen::None {
            let same_stack = self
                .active_stack_popup_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&stack.id));
            self.dismiss_popup(same_stack);
            if same_stack {
                return false;
            }
        }
        self.pending_stack_popup = Some(PendingStackPopup {
            anchor: (anchor_x, anchor_top_y),
            monitor_rect,
            theme: theme.clone(),
            dpi_scale,
            stack,
            lang,
            dcomp_ctx: self.dcomp_ctx.clone(),
            capture_source: self
                .gpu_glass
                .as_deref()
                .and_then(GpuDockGlass::capture_source),
            asked_at: Instant::now(),
        });
        true
    }

    fn take_stack_popup(&mut self) -> Option<PendingStackPopup> {
        self.pending_stack_popup
            .take()
            .filter(|popup| context_menu_still_wanted(popup.asked_at, Instant::now()))
    }

    pub fn set_context_menu_theme(&mut self, theme: &DockTheme) {
        if let Some(menu) = &mut self.pending_context_menu {
            menu.theme = theme.clone();
        }
        if let Some(update) = &self.menu_theme_update {
            update.replace(Some(theme.clone()));
        }
    }

    /// Runs the blocking event-driven Win32 message loop until `PostQuitMessage`.
    pub fn run_event_loop(mut self, handler: &mut dyn DockWindowHandler) {
        let hwnd = self.hwnd;
        let input_hwnd = self.input_hwnd;
        let ctx = RefCell::new(WndProcContext {
            window: &mut self,
            handler,
        });
        let ctx_ptr = (&raw const ctx) as isize;

        // SAFETY: `ctx` stays on this UI thread and is detached before the loop returns.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr);
            SetWindowLongPtrW(input_hwnd, GWLP_USERDATA, ctx_ptr);
        }

        let mut msg = MSG::default();
        // SAFETY: Standard blocking message pump on the window's owner thread.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // A popup can ask for the next as it closes (a Dock menu right-clicked for while a
            // top-bar panel was open): run them one after another, with no message in between.
            loop {
                let pending = ctx.borrow_mut().window.take_context_menu();
                if let Some(menu) = pending {
                    let theme_update = Rc::new(RefCell::new(None));
                    {
                        let mut context = ctx.borrow_mut();
                        context.window.set_popup(PopupOpen::OfTheDock);
                        context.window.menu_theme_update = Some(theme_update.clone());
                    }
                    // The popup pumps messages from this thread. Run it with no handler or window
                    // borrow held so Dock animation/input can still process queued messages.
                    let action = menu.show(&theme_update);
                    let mut context = ctx.borrow_mut();
                    let WndProcContext { window, handler } = &mut *context;
                    window.set_popup(PopupOpen::None);
                    window.menu_theme_update = None;
                    if let Some(action) = action {
                        handler.on_event(window, DockWindowEvent::ContextMenuSelected(action));
                    }
                    continue;
                }
                let pending_stack = ctx.borrow_mut().window.take_stack_popup();
                if let Some(popup) = pending_stack {
                    let stack_id = popup.stack.id.clone();
                    {
                        let mut context = ctx.borrow_mut();
                        context.window.set_popup(PopupOpen::OfTheDock);
                        context.window.active_stack_popup_id = Some(stack_id.clone());
                    }
                    let view_override = RefCell::new(None);
                    let backdrop = GlassBackdropContext {
                        dcomp_ctx: popup.dcomp_ctx.as_deref(),
                        capture_source: popup.capture_source.as_ref(),
                        host_backdrop: None,
                        liquid_droplet: true,
                        dock_material: true,
                        hands_back_foreground: false,
                        instant_open: false,
                    };
                    let outcome = show_stack_panel(
                        popup.anchor,
                        popup.monitor_rect,
                        &popup.theme,
                        popup.dpi_scale,
                        popup.stack,
                        popup.lang,
                        backdrop,
                        &|mode| {
                            *view_override.borrow_mut() = Some(mode);
                        },
                    );
                    let view_mode_changed = view_override.into_inner();
                    let mut context = ctx.borrow_mut();
                    let WndProcContext { window, handler } = &mut *context;
                    window.set_popup(PopupOpen::None);
                    window.active_stack_popup_id = None;
                    handler.on_event(
                        window,
                        DockWindowEvent::StackPanelFinished {
                            stack_id,
                            outcome,
                            view_mode_changed,
                        },
                    );
                    continue;
                }
                let modal_job = {
                    let mut context = ctx.borrow_mut();
                    let WndProcContext { window, handler } = &mut *context;
                    if std::mem::take(&mut window.pending_top_bar_modal)
                        && window.popup == PopupOpen::None
                    {
                        let job = handler.take_top_bar_modal(window);
                        if let Some(job) = &job {
                            window.set_popup(if job.comes_out_of_the_dock() {
                                PopupOpen::OfTheDock
                            } else {
                                PopupOpen::Elsewhere
                            });
                        }
                        job
                    } else {
                        None
                    }
                };
                let Some(job) = modal_job else {
                    break;
                };
                // Runs completely OUTSIDE `ctx.borrow_mut()` so Dock/bar/hotkey messages pump
                // cleanly during modal top-bar menus & panels with ZERO re-entrancy stalls!
                let effect = job.run();
                let mut context = ctx.borrow_mut();
                let WndProcContext { window, handler } = &mut *context;
                window.set_popup(PopupOpen::None);
                handler.finish_top_bar_modal(window, effect);
            }
        }

        // SAFETY: The HWNDs remain alive while userdata is cleared.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            SetWindowLongPtrW(input_hwnd, GWLP_USERDATA, 0);
        }
    }
}

impl PendingContextMenu {
    fn show(self, update: &RefCell<Option<DockTheme>>) -> Option<ContextMenuAction> {
        let Self {
            anchor,
            monitor_rect,
            theme,
            dpi_scale,
            state,
            dcomp_ctx,
            capture_source,
            asked_at: _,
        } = self;
        const CMD_PIN: u32 = 1001;
        const CMD_UNPIN: u32 = 1002;
        const CMD_CLOSE: u32 = 1003;
        const CMD_THEME: u32 = 1004;
        const CMD_REPLACE_TASKBAR: u32 = 1005;
        const CMD_AUTOSTART: u32 = 1006;
        const CMD_EXIT: u32 = 1007;
        const CMD_SETTINGS: u32 = 1010;
        const CMD_LAUNCHER: u32 = 1014;
        const CMD_OPEN_TRASH: u32 = 1011;
        const CMD_EMPTY_TRASH: u32 = 1012;
        const CMD_ADD_FOLDER: u32 = 1013;
        const CMD_RESTORE_MINIMIZED: u32 = 1015;
        const CMD_CLOSE_MINIMIZED: u32 = 1016;
        const CMD_STACK_SORT_NAME: u32 = 1020;
        const CMD_STACK_SORT_MODIFIED: u32 = 1021;
        const CMD_STACK_SORT_CREATED: u32 = 1022;
        const CMD_STACK_SORT_KIND: u32 = 1023;
        const CMD_STACK_DISPLAY_FOLDER: u32 = 1030;
        const CMD_STACK_DISPLAY_STACK: u32 = 1031;
        const CMD_STACK_VIEW_AUTO: u32 = 1040;
        const CMD_STACK_VIEW_FAN: u32 = 1041;
        const CMD_STACK_VIEW_GRID: u32 = 1042;
        const CMD_STACK_VIEW_LIST: u32 = 1043;
        const CMD_STACK_OPEN_FINDER: u32 = 1050;
        const CMD_STACK_REMOVE: u32 = 1051;
        const CMD_SHOW_ALL_WINDOWS: u32 = 1060;
        const CMD_MINIMIZE_ALL_WINDOWS: u32 = 1061;
        const CMD_CLOSE_ALL_WINDOWS: u32 = 1062;
        const CMD_MINIMIZE_SINGLE: u32 = 1063;
        const CMD_OPEN_ITEM: u32 = 1064;
        const CMD_REMOVE_RECENT: u32 = 1065;
        const CMD_CHANGE_ICON: u32 = 1066;
        const CMD_RESTORE_ICON: u32 = 1067;
        const CMD_SHORTCUT_BASE: u32 = 1100;
        const CMD_WINDOW_BASE: u32 = 2000;
        let s = ui_strings(state.lang);
        let state_minimized = state.minimized_window;

        let listed_windows: Vec<ContextMenuWindowEntry> = state
            .item_windows
            .into_iter()
            .take(MAX_DOCK_MENU_WINDOWS)
            .collect();
        let mut entries = Vec::with_capacity(14 + listed_windows.len());
        if let Some(stack) = state.stack_state {
            entries.push(GlassMenuEntry::Submenu {
                label: s.stack_sort_by.to_string(),
                icon: GlassMenuIcon::ViewList,
                items: vec![
                    GlassMenuEntry::Item {
                        id: CMD_STACK_SORT_NAME,
                        label: s.stack_sort_name.to_string(),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: stack.sort_by == StackSortBy::Name,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_SORT_MODIFIED,
                        label: s.stack_sort_date_modified.to_string(),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: stack.sort_by == StackSortBy::DateModified,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_SORT_CREATED,
                        label: s.stack_sort_date_created.to_string(),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: stack.sort_by == StackSortBy::DateCreated,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_SORT_KIND,
                        label: s.stack_sort_kind.to_string(),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: stack.sort_by == StackSortBy::Kind,
                        destructive: false,
                        enabled: true,
                    },
                ],
            });
            entries.push(GlassMenuEntry::Submenu {
                label: s.stack_display_as.to_string(),
                icon: GlassMenuIcon::Folder,
                items: vec![
                    GlassMenuEntry::Item {
                        id: CMD_STACK_DISPLAY_FOLDER,
                        label: s.stack_display_folder.to_string(),
                        icon: GlassMenuIcon::Folder,
                        shortcut_text: None,
                        checked: stack.display_as == StackDisplayAs::Folder,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_DISPLAY_STACK,
                        label: s.stack_display_stack.to_string(),
                        icon: GlassMenuIcon::ViewIcons,
                        shortcut_text: None,
                        checked: stack.display_as == StackDisplayAs::Stack,
                        destructive: false,
                        enabled: true,
                    },
                ],
            });
            entries.push(GlassMenuEntry::Submenu {
                label: s.stack_view_as.to_string(),
                icon: GlassMenuIcon::ViewIcons,
                items: vec![
                    GlassMenuEntry::Item {
                        id: CMD_STACK_VIEW_AUTO,
                        label: s.stack_view_auto.to_string(),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: stack.view_mode == StackViewMode::Auto,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_VIEW_FAN,
                        label: s.stack_view_fan.to_string(),
                        icon: GlassMenuIcon::ViewColumns,
                        shortcut_text: None,
                        checked: stack.view_mode == StackViewMode::Fan,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_VIEW_GRID,
                        label: s.stack_view_grid.to_string(),
                        icon: GlassMenuIcon::ViewIcons,
                        shortcut_text: None,
                        checked: stack.view_mode == StackViewMode::Grid,
                        destructive: false,
                        enabled: true,
                    },
                    GlassMenuEntry::Item {
                        id: CMD_STACK_VIEW_LIST,
                        label: s.stack_view_list.to_string(),
                        icon: GlassMenuIcon::ViewList,
                        shortcut_text: None,
                        checked: stack.view_mode == StackViewMode::List,
                        destructive: false,
                        enabled: true,
                    },
                ],
            });
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::Item {
                id: CMD_STACK_OPEN_FINDER,
                label: s.stack_open_in_finder.to_string(),
                icon: GlassMenuIcon::Open,
                shortcut_text: None,
                checked: false,
                destructive: false,
                enabled: true,
            });
            entries.push(GlassMenuEntry::Item {
                id: CMD_STACK_REMOVE,
                label: s.stack_remove_from_dock.to_string(),
                icon: GlassMenuIcon::Unpin,
                shortcut_text: None,
                checked: false,
                destructive: true,
                enabled: true,
            });
            entries.push(GlassMenuEntry::Separator);
        } else if state.minimized_window.is_some() {
            // As macOS: the window comes back out of its tile, or closes.
            entries.push(GlassMenuEntry::Item {
                id: CMD_RESTORE_MINIMIZED,
                label: s.dock_menu_open.to_string(),
                icon: GlassMenuIcon::Open,
                shortcut_text: None,
                checked: false,
                destructive: false,
                enabled: true,
            });
            entries.push(GlassMenuEntry::Item {
                id: CMD_CLOSE_MINIMIZED,
                label: s.dock_menu_close.to_string(),
                icon: GlassMenuIcon::Close,
                shortcut_text: None,
                checked: false,
                destructive: true,
                enabled: true,
            });
            entries.push(GlassMenuEntry::Separator);
        } else if let Some(is_full) = state.trash_state {
            entries.push(GlassMenuEntry::Item {
                id: CMD_OPEN_TRASH,
                label: s.dock_menu_open.to_string(),
                icon: GlassMenuIcon::Open,
                shortcut_text: None,
                checked: false,
                destructive: false,
                enabled: true,
            });
            if is_full {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_EMPTY_TRASH,
                    label: s.dock_menu_empty_trash.to_string(),
                    icon: GlassMenuIcon::EmptyTrash,
                    shortcut_text: None,
                    checked: false,
                    destructive: true,
                    enabled: true,
                });
            }
            entries.push(GlassMenuEntry::Separator);
        } else if let Some((is_pinned, is_running)) = state.item_state {
            if !listed_windows.is_empty() {
                for (idx, win) in listed_windows.iter().enumerate() {
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_WINDOW_BASE + idx as u32,
                        label: format_dock_window_label(
                            &win.title,
                            &win.app_name,
                            win.is_minimized,
                            s.switcher_minimized,
                        ),
                        icon: GlassMenuIcon::None,
                        shortcut_text: None,
                        checked: win.is_focused && !win.is_minimized,
                        destructive: false,
                        enabled: true,
                    });
                }
                entries.push(GlassMenuEntry::Separator);
            }
            for (idx, name) in state.item_shortcuts.iter().enumerate() {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_SHORTCUT_BASE + idx as u32,
                    label: name.clone(),
                    icon: GlassMenuIcon::None,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                    enabled: true,
                });
            }
            if !state.item_shortcuts.is_empty() {
                entries.push(GlassMenuEntry::Separator);
            }
            if state.item_is_recent && !is_running && !is_pinned {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_OPEN_ITEM,
                    label: s.dock_menu_open.to_string(),
                    icon: GlassMenuIcon::Open,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                    enabled: true,
                });
            }
            if is_pinned {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_UNPIN,
                    label: s.dock_menu_unpin.to_string(),
                    icon: GlassMenuIcon::Unpin,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                    enabled: true,
                });
            } else {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_PIN,
                    label: s.dock_menu_pin.to_string(),
                    icon: GlassMenuIcon::Pin,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                    enabled: true,
                });
                if state.item_is_recent && !is_running {
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_REMOVE_RECENT,
                        label: s.dock_menu_remove_recent.to_string(),
                        icon: GlassMenuIcon::Unpin,
                        shortcut_text: None,
                        checked: false,
                        destructive: false,
                        enabled: true,
                    });
                }
            }
            // As on macOS, where a picture pasted on an app's icon becomes its icon.
            entries.push(GlassMenuEntry::Item {
                id: CMD_CHANGE_ICON,
                label: s.dock_menu_change_icon.to_string(),
                icon: GlassMenuIcon::Appearance,
                shortcut_text: None,
                checked: false,
                destructive: false,
                enabled: true,
            });
            if state.item_has_custom_icon {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_RESTORE_ICON,
                    label: s.dock_menu_restore_icon.to_string(),
                    icon: GlassMenuIcon::Undo,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                    enabled: true,
                });
            }
            if is_running {
                if listed_windows.len() >= 2 {
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_SHOW_ALL_WINDOWS,
                        label: s.dock_menu_show_all_windows.to_string(),
                        icon: GlassMenuIcon::ShowAll,
                        shortcut_text: None,
                        checked: false,
                        destructive: false,
                        enabled: true,
                    });
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_MINIMIZE_ALL_WINDOWS,
                        label: s.dock_menu_minimize_all.to_string(),
                        icon: GlassMenuIcon::Minimize,
                        shortcut_text: None,
                        checked: false,
                        destructive: false,
                        enabled: true,
                    });
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_CLOSE_ALL_WINDOWS,
                        label: s.dock_menu_close_all.to_string(),
                        icon: GlassMenuIcon::Close,
                        shortcut_text: None,
                        checked: false,
                        destructive: true,
                        enabled: true,
                    });
                } else {
                    if let Some(only) = listed_windows.first() {
                        if only.is_minimized {
                            entries.push(GlassMenuEntry::Item {
                                id: CMD_WINDOW_BASE,
                                label: s.dock_menu_show.to_string(),
                                icon: GlassMenuIcon::Open,
                                shortcut_text: None,
                                checked: false,
                                destructive: false,
                                enabled: true,
                            });
                        } else {
                            entries.push(GlassMenuEntry::Item {
                                id: CMD_MINIMIZE_SINGLE,
                                label: s.minimize.to_string(),
                                icon: GlassMenuIcon::Minimize,
                                shortcut_text: None,
                                checked: false,
                                destructive: false,
                                enabled: true,
                            });
                        }
                    }
                    entries.push(GlassMenuEntry::Item {
                        id: CMD_CLOSE,
                        label: s.dock_menu_close.to_string(),
                        icon: GlassMenuIcon::Close,
                        shortcut_text: None,
                        checked: false,
                        destructive: true,
                        enabled: true,
                    });
                }
            }
            entries.push(GlassMenuEntry::Separator);
        } else {
            entries.push(GlassMenuEntry::Item {
                id: CMD_ADD_FOLDER,
                label: s.dock_menu_add_folder.to_string(),
                icon: GlassMenuIcon::NewFolder,
                shortcut_text: None,
                checked: false,
                destructive: false,
                enabled: true,
            });
            entries.push(GlassMenuEntry::Separator);
        }

        entries.push(GlassMenuEntry::Item {
            id: CMD_LAUNCHER,
            label: s.launcher.to_string(),
            icon: GlassMenuIcon::ViewIcons,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_REPLACE_TASKBAR,
            label: s.dock_menu_replace_taskbar.to_string(),
            icon: GlassMenuIcon::Taskbar,
            shortcut_text: None,
            checked: state.replace_taskbar,
            destructive: false,
            enabled: true,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_AUTOSTART,
            label: s.dock_menu_autostart.to_string(),
            icon: GlassMenuIcon::Autostart,
            shortcut_text: None,
            checked: state.autostart_enabled,
            destructive: false,
            enabled: true,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_THEME,
            label: s.appearance.to_string(),
            icon: GlassMenuIcon::Appearance,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_SETTINGS,
            label: s.dock_menu_settings.to_string(),
            icon: GlassMenuIcon::Settings,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled: true,
        });
        entries.push(GlassMenuEntry::Separator);
        entries.push(GlassMenuEntry::Item {
            id: CMD_EXIT,
            label: s.dock_menu_quit.to_string(),
            icon: GlassMenuIcon::Quit,
            shortcut_text: None,
            checked: false,
            destructive: true,
            enabled: true,
        });

        let cmd = show_glass_context_menu_with_capture(
            anchor,
            monitor_rect,
            &theme,
            dpi_scale,
            &entries,
            dcomp_ctx.as_deref(),
            capture_source.as_ref(),
            update,
        )?;
        match cmd {
            id if id >= CMD_WINDOW_BASE => {
                let idx = (id - CMD_WINDOW_BASE) as usize;
                listed_windows
                    .get(idx)
                    .map(|w| ContextMenuAction::FocusWindow(w.id))
            }
            id if (CMD_SHORTCUT_BASE..CMD_WINDOW_BASE).contains(&id) => {
                Some(ContextMenuAction::SiteShortcut((id - CMD_SHORTCUT_BASE) as usize))
            }
            CMD_MINIMIZE_SINGLE => listed_windows
                .first()
                .map(|w| ContextMenuAction::MinimizeWindow(w.id)),
            CMD_SHOW_ALL_WINDOWS => Some(ContextMenuAction::ShowAllWindows),
            CMD_MINIMIZE_ALL_WINDOWS => Some(ContextMenuAction::MinimizeAllWindows),
            CMD_CLOSE_ALL_WINDOWS => Some(ContextMenuAction::CloseAllWindows),
            CMD_OPEN_ITEM => Some(ContextMenuAction::OpenItem),
            CMD_REMOVE_RECENT => Some(ContextMenuAction::RemoveRecent),
            CMD_CHANGE_ICON => Some(ContextMenuAction::ChangeIcon),
            CMD_RESTORE_ICON => Some(ContextMenuAction::RestoreIcon),
            CMD_PIN => Some(ContextMenuAction::PinItem),
            CMD_UNPIN => Some(ContextMenuAction::UnpinItem),
            CMD_CLOSE => Some(ContextMenuAction::CloseWindow),
            CMD_OPEN_TRASH => Some(ContextMenuAction::OpenTrash),
            CMD_RESTORE_MINIMIZED => state_minimized.map(ContextMenuAction::RestoreWindow),
            CMD_CLOSE_MINIMIZED => state_minimized.map(ContextMenuAction::CloseOneWindow),
            CMD_EMPTY_TRASH => Some(ContextMenuAction::EmptyTrash),
            CMD_ADD_FOLDER => Some(ContextMenuAction::AddFolderToDock),
            CMD_STACK_SORT_NAME => Some(ContextMenuAction::StackSort(StackSortBy::Name)),
            CMD_STACK_SORT_MODIFIED => {
                Some(ContextMenuAction::StackSort(StackSortBy::DateModified))
            }
            CMD_STACK_SORT_CREATED => Some(ContextMenuAction::StackSort(StackSortBy::DateCreated)),
            CMD_STACK_SORT_KIND => Some(ContextMenuAction::StackSort(StackSortBy::Kind)),
            CMD_STACK_DISPLAY_FOLDER => {
                Some(ContextMenuAction::StackDisplay(StackDisplayAs::Folder))
            }
            CMD_STACK_DISPLAY_STACK => Some(ContextMenuAction::StackDisplay(StackDisplayAs::Stack)),
            CMD_STACK_VIEW_AUTO => Some(ContextMenuAction::StackView(StackViewMode::Auto)),
            CMD_STACK_VIEW_FAN => Some(ContextMenuAction::StackView(StackViewMode::Fan)),
            CMD_STACK_VIEW_GRID => Some(ContextMenuAction::StackView(StackViewMode::Grid)),
            CMD_STACK_VIEW_LIST => Some(ContextMenuAction::StackView(StackViewMode::List)),
            CMD_STACK_OPEN_FINDER => Some(ContextMenuAction::StackOpenInFinder),
            CMD_STACK_REMOVE => Some(ContextMenuAction::StackRemove),
            CMD_THEME => Some(ContextMenuAction::ToggleTheme),
            CMD_SETTINGS => Some(ContextMenuAction::OpenSettings),
            CMD_LAUNCHER => Some(ContextMenuAction::OpenLauncher),
            CMD_REPLACE_TASKBAR => Some(ContextMenuAction::ToggleReplaceTaskbar),
            CMD_AUTOSTART => Some(ContextMenuAction::ToggleAutostart),
            CMD_EXIT => Some(ContextMenuAction::ExitShell),
            _ => None,
        }
    }
}

impl Drop for LayeredDockWindow {
    fn drop(&mut self) {
        self.vsync_pacer.set_active(false);
        if let Some(prev) = self.saved_thread_priority.take() {
            // SAFETY: Restores original UI thread priority on window teardown.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(prev));
            }
        }
        // Revoke OLE IDropTarget BEFORE destroying `input_hwnd`.
        self.drop_target = None;
        // Drop DirectComposition surface cleanly BEFORE destroying the HWND.
        self.gpu_glass = None;
        self.dcomp_surface = None;
        // SAFETY: The input window belongs to this UI thread and its context is detached.
        unsafe {
            let _ = DestroyWindow(self.input_hwnd);
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Stops timers, deregisters shell hook, and destroys the owned Win32 window.
            unsafe {
                if self.shell_hook_registered {
                    let _ = DeregisterShellHookWindow(self.hwnd);
                }
                let _ = KillTimer(Some(self.hwnd), HEARTBEAT_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), VISIBILITY_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), CLOCK_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), MENUBAR_STATUS_TIMER_ID);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// Converts a client-space coordinate `(x, y)` on `src_hwnd` (either the visual HWND or the
/// interactive input HWND) into visual-canvas-local `(lx, ly)` plus screen `(sx, sy)`.
#[inline]
fn to_visual_and_screen_coords(
    src_hwnd: HWND,
    visual_hwnd: HWND,
    cx: i32,
    cy: i32,
) -> (f32, f32, i32, i32) {
    let mut screen_pt = POINT { x: cx, y: cy };
    // SAFETY: Maps `src_hwnd` client coords to screen space.
    let _ = unsafe { ClientToScreen(src_hwnd, &mut screen_pt) };
    if src_hwnd == visual_hwnd {
        return (cx as f32, cy as f32, screen_pt.x, screen_pt.y);
    }
    let mut vis_pt = screen_pt;
    // SAFETY: Maps screen coords into visual Dock canvas local space.
    let _ = unsafe { ScreenToClient(visual_hwnd, &mut vis_pt) };
    (vis_pt.x as f32, vis_pt.y as f32, screen_pt.x, screen_pt.y)
}

struct WndProcContext<'a> {
    window: &'a mut LayeredDockWindow,
    handler: &'a mut dyn DockWindowHandler,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettingChangeScope {
    pub(crate) wallpaper_or_color: bool,
    pub(crate) display_or_workarea: bool,
}

pub(crate) fn classify_setting_change_parts(
    spi: usize,
    section: Option<&str>,
) -> SettingChangeScope {
    if spi == SPI_SETDESKWALLPAPER.0 as usize || spi == SPI_SETDESKPATTERN.0 as usize {
        return SettingChangeScope {
            wallpaper_or_color: true,
            display_or_workarea: false,
        };
    }
    if spi == SPI_SETWORKAREA.0 as usize {
        return SettingChangeScope {
            wallpaper_or_color: false,
            display_or_workarea: true,
        };
    }
    if let Some(sec) = section {
        let relevant_wp = sec.eq_ignore_ascii_case("Desktop")
            || sec.eq_ignore_ascii_case(r"Control Panel\Desktop")
            || sec.eq_ignore_ascii_case(r"Control Panel\Colors")
            || sec.eq_ignore_ascii_case("ImmersiveColorSet")
            || sec.eq_ignore_ascii_case("WindowsThemeElement");
        return SettingChangeScope {
            wallpaper_or_color: relevant_wp,
            display_or_workarea: false,
        };
    }
    if spi == 0 {
        return SettingChangeScope {
            wallpaper_or_color: true,
            display_or_workarea: true,
        };
    }
    SettingChangeScope {
        wallpaper_or_color: false,
        display_or_workarea: false,
    }
}

pub(crate) fn is_relevant_setting_change(wparam: WPARAM, lparam: LPARAM) -> SettingChangeScope {
    let section_owned = if lparam.0 != 0 {
        let ptr = lparam.0 as *const u16;
        let mut len = 0usize;
        // SAFETY: `WM_SETTINGCHANGE` `lparam` points to a NUL-terminated UTF-16 section name
        // while inside the window procedure; cap scan at 128 code units.
        unsafe {
            while len < 128 && *ptr.add(len) != 0 {
                len += 1;
            }
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                ptr, len,
            )))
        }
    } else {
        None
    };
    classify_setting_change_parts(wparam.0, section_owned.as_deref())
}

/// Routes OLE `IDropTarget::DragEnter` / `DragOver` into the active Dock handler.
pub(crate) fn on_ole_drag_over(
    input_hwnd: HWND,
    visual_hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
    has_files: bool,
    has_dirs: bool,
) -> bool {
    // SAFETY: Reads `GWLP_USERDATA` installed by `run_event_loop` on this UI thread.
    let raw = unsafe { GetWindowLongPtrW(input_hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return false;
    }
    let cell = unsafe { &*(raw as *const RefCell<WndProcContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        return false;
    };
    let mut pt = POINT {
        x: screen_x,
        y: screen_y,
    };
    // SAFETY: Maps screen coordinates into visual Dock canvas local space.
    let _ = unsafe { ScreenToClient(visual_hwnd, &mut pt) };
    let (lx, ly) = (pt.x as f32, pt.y as f32);
    let ctx = &mut *context;
    let accepts = ctx
        .handler
        .accepts_external_drop(lx, ly, has_files, has_dirs);
    ctx.handler.on_event(
        ctx.window,
        DockWindowEvent::ExternalDragOver {
            local_x: lx,
            local_y: ly,
            has_files,
            has_dirs,
        },
    );
    accepts
}

/// Routes OLE `IDropTarget::DragLeave` into the active Dock handler.
pub(crate) fn on_ole_drag_leave(input_hwnd: HWND) {
    // SAFETY: Reads `GWLP_USERDATA` installed by `run_event_loop` on this UI thread.
    let raw = unsafe { GetWindowLongPtrW(input_hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return;
    }
    let cell = unsafe { &*(raw as *const RefCell<WndProcContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        return;
    };
    let ctx = &mut *context;
    ctx.handler
        .on_event(ctx.window, DockWindowEvent::ExternalDragLeave);
}

/// Routes OLE `IDropTarget::Drop` into the active Dock handler.
pub(crate) fn on_ole_drop_files(
    input_hwnd: HWND,
    visual_hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
    paths: Vec<PathBuf>,
    copy: bool,
) -> bool {
    // SAFETY: Reads `GWLP_USERDATA` installed by `run_event_loop` on this UI thread.
    let raw = unsafe { GetWindowLongPtrW(input_hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return false;
    }
    let cell = unsafe { &*(raw as *const RefCell<WndProcContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        return false;
    };
    let mut pt = POINT {
        x: screen_x,
        y: screen_y,
    };
    // SAFETY: Maps screen coordinates into visual Dock canvas local space.
    let _ = unsafe { ScreenToClient(visual_hwnd, &mut pt) };
    let (lx, ly) = (pt.x as f32, pt.y as f32);
    let has_dirs = paths.iter().any(|p| p.is_dir());
    let ctx = &mut *context;
    let accepts = !paths.is_empty() && ctx.handler.accepts_external_drop(lx, ly, true, has_dirs);
    if accepts {
        ctx.handler.on_event(
            ctx.window,
            DockWindowEvent::ExternalFilesDropped {
                local_x: lx,
                local_y: ly,
                paths,
                copy,
            },
        );
    } else {
        ctx.handler
            .on_event(ctx.window, DockWindowEvent::ExternalDragLeave);
    }
    accepts
}

/// Cancels an active icon drag, optionally releasing mouse capture, and returns focus.
fn cancel_active_drag(ctx: &mut WndProcContext<'_>, release_capture: bool) {
    ctx.window.drag_active = false;
    ctx.window.press_origin = None;
    ctx.window.press_target = None;
    ctx.window.mouse_down = false;
    ctx.window.tracking_mouse_leave = false;
    if release_capture {
        // SAFETY: Releases capture held by this UI-thread window during drag.
        let _ = unsafe { ReleaseCapture() };
    }
    ctx.handler
        .on_event(ctx.window, DockWindowEvent::DragCancel);
    ctx.handler
        .on_event(ctx.window, DockWindowEvent::LeftRelease);
    ctx.window.focus_return.restore();
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // An app waits for the answer: it is given even while the Dock is at something else.
    if crate::win_anim::opening::answer_without_cover(msg, wparam, lparam) {
        return LRESULT(0);
    }
    // SAFETY: Reads the `GWLP_USERDATA` pointer installed exclusively by `run_event_loop`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        // SAFETY: Default window handling before loop attachment or after teardown.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Both Dock HWNDs refer to the same live, thread-local RefCell.
    let cell = unsafe { &*(raw as *const RefCell<WndProcContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        // SetWindowPos and other synchronous Win32 calls may reenter the window procedure.
        if matches!(
            msg,
            WM_APP_LIVE_FRAME
                | WM_APP_ANIM_VSYNC
                | WM_APP_WINDOWS_READY
                | WM_APP_ICON_READY
                | WM_APP_DOCK_IPC
                | WM_APP_TRASH_NOTIFY
                | WM_APP_TRASH_READY
                | crate::menu_bar_controller::WM_APP_MENUBAR_TRAY_SYNC
                | crate::system_tray::WM_APP_TRAY_READY
        ) {
            // The producer coalesces this message until the UI consumes it.
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if msg == WM_APP_APPBAR_CALLBACK
            || msg == taskbar_created_message()
            || msg == shell_hook_message()
            || (msg == WM_APP_MENUBAR_EVENT && wparam.0 & 0xFFFF == MENUBAR_EV_TICK)
        {
            // SAFETY: They carry plain values: re-post them as they came.
            let _ = unsafe { PostMessageW(Some(hwnd), msg, wparam, lparam) };
            return LRESULT(0);
        }
        if matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SYSCOLORCHANGE) {
            // SAFETY: Re-posts the exact display/color notification asynchronously.
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if msg == WM_MOUSEACTIVATE {
            // Reentrant click: never let the default activation steal focus for a gesture the
            // outer handler cannot classify.
            return LRESULT(MA_NOACTIVATE as isize);
        }
        if msg == WM_SETTINGCHANGE {
            let scope = is_relevant_setting_change(wparam, lparam);
            if scope.wallpaper_or_color || scope.display_or_workarea {
                // SAFETY: Pointer-valued `lparam` is transient, so re-post `(0, 0)` only when relevant.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)) };
            }
            return LRESULT(0);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let ctx = &mut *context;

    if msg == WM_APP_APPBAR_CALLBACK && hwnd == ctx.window.hwnd {
        ctx.handler.on_event(
            ctx.window,
            DockWindowEvent::AppBar(AppBarNotice::decode(wparam, lparam)),
        );
        return LRESULT(0);
    }
    if msg == taskbar_created_message() {
        if hwnd == ctx.window.hwnd && !crate::system_tray::is_recent_self_taskbar_broadcast() {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::ExplorerRestarted);
        }
        return LRESULT(0);
    }
    if msg == shell_hook_message() {
        if hwnd == ctx.window.hwnd && wparam.0 == HSHELL_FLASH && lparam.0 != 0 {
            let win_id = WindowId(lparam.0 as usize as u64);
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowAttention(win_id));
        }
        return LRESULT(0);
    }

    match msg {
        WM_ERASEBKGND => {
            // Never let GDI erase a DirectComposition / layered surface (prevents white flashes).
            return LRESULT(1);
        }
        WM_PAINT => {
            // SAFETY: Marks client area valid without GDI repainting over GPU/layered alpha surface.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => {
            if hwnd == ctx.window.input_hwnd && (lparam.0 >> 16) as u32 == WM_LBUTTONDOWN {
                let mut pt = POINT::default();
                // SAFETY: Reads the cursor and maps it into the input window's client area.
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, pt.x, pt.y);
                if ctx.handler.activates_on_press(lx, ly) {
                    // SAFETY: Read-only query of the app that owns the foreground before the press.
                    let previous = unsafe { GetForegroundWindow() };
                    ctx.window.focus_return = FocusReturn {
                        input: ctx.window.input_hwnd.0 as isize,
                        previous: if previous == ctx.window.input_hwnd {
                            ctx.window.focus_return.previous
                        } else {
                            // Over the launcher or a menu, which closes: the app under it.
                            app_to_return_to(previous).map_or(0, |app| app.0 as isize)
                        },
                    };
                    return LRESULT(MA_ACTIVATE as isize);
                }
            }
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_NCHITTEST => {
            if hwnd != ctx.window.input_hwnd {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: Converts screen point to window-local coordinates.
            let _ = unsafe { ScreenToClient(ctx.window.hwnd, &mut pt) };
            if ctx.handler.hit_test_interactive(pt.x as f32, pt.y as f32) {
                return LRESULT(HTCLIENT as isize);
            }
            return LRESULT(HTTRANSPARENT as isize);
        }
        WM_MOUSEMOVE => {
            if !ctx.window.tracking_mouse_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: Requests a single `WM_MOUSELEAVE` notification when cursor exits.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    ctx.window.tracking_mouse_leave = true;
                }
            }
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            if ctx.window.drag_active {
                // SAFETY: Read-only key state query so Escape cancels even when the Dock did not
                // activate (e.g. dragging the currently active app's icon).
                let esc_down =
                    (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0;
                if esc_down {
                    cancel_active_drag(ctx, true);
                } else {
                    ctx.handler
                        .on_event(ctx.window, DockWindowEvent::DragMove(lx, ly));
                }
                return LRESULT(0);
            }
            if let Some((ox, oy)) = ctx.window.press_origin
                && ctx.window.press_target.is_some()
            {
                if ctx.handler.can_drag_target(ox, oy)
                    && drag_threshold_exceeded((ox, oy), (lx, ly))
                {
                    ctx.window.drag_active = true;
                    ctx.window.release_glass_pointer();
                    ctx.handler.on_event(
                        ctx.window,
                        DockWindowEvent::DragStart {
                            origin_x: ox,
                            origin_y: oy,
                            x: lx,
                            y: ly,
                        },
                    );
                }
                return LRESULT(0);
            }
            ctx.window.move_glass_pointer(lx, ly, false);
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseMove(lx, ly));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            ctx.window.tracking_mouse_leave = false;
            if ctx.window.drag_active {
                return LRESULT(0);
            }
            ctx.window.release_glass_pointer();
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            ctx.window.mouse_down = true;
            ctx.window.drag_active = false;
            ctx.window.suppress_rbutton_up = false;
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            // Classify the press now so a release over a different icon cannot fabricate a click.
            ctx.window.press_target = ctx.handler.click_target(lx, ly);
            if ctx.window.press_target.is_some() {
                ctx.window.press_origin = Some((lx, ly));
                // SAFETY: Captures the mouse on this UI-thread window while the button is down so
                // drags and releases outside the Dock still complete or cancel cleanly.
                let _ = unsafe { SetCapture(hwnd) };
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LeftPress(lx, ly));
            } else {
                ctx.window.press_origin = None;
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            let was_dragging = std::mem::take(&mut ctx.window.drag_active);
            ctx.window.press_origin = None;
            let release_target = if was_dragging {
                None
            } else {
                ctx.handler.click_target(lx, ly)
            };
            let synthetic = !std::mem::take(&mut ctx.window.mouse_down);
            let press_target = ctx.window.press_target.take();
            if press_target.is_some() || was_dragging {
                // SAFETY: Releases the capture taken on WM_LBUTTONDOWN by this thread.
                let _ = unsafe { ReleaseCapture() };
                if was_dragging {
                    ctx.window.tracking_mouse_leave = false;
                    ctx.handler.on_event(ctx.window, DockWindowEvent::DragEnd);
                }
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LeftRelease);
            }
            if !was_dragging {
                ctx.window.move_glass_pointer(lx, ly, true);
            }
            if dock_click_outcome(press_target, release_target, synthetic, was_dragging)
                == ClickOutcome::Emit
            {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LeftClick(lx, ly));
            } else if press_target.is_some() || was_dragging {
                // Drag or cancelled press: give the foreground straight back.
                ctx.window.focus_return.restore();
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 == VK_ESCAPE.0 as usize && ctx.window.drag_active {
                cancel_active_drag(ctx, true);
                return LRESULT(0);
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if ctx.window.drag_active {
                cancel_active_drag(ctx, false);
            } else if ctx.window.press_target.take().is_some() {
                ctx.window.press_origin = None;
                ctx.window.mouse_down = false;
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LeftRelease);
                ctx.window.focus_return.restore();
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            if ctx.window.drag_active {
                ctx.window.suppress_rbutton_up = true;
                cancel_active_drag(ctx, true);
                return LRESULT(0);
            }
        }
        WM_RBUTTONUP => {
            if std::mem::take(&mut ctx.window.suppress_rbutton_up) {
                return LRESULT(0);
            }
            if ctx.window.drag_active {
                cancel_active_drag(ctx, true);
                return LRESULT(0);
            }
            if ctx.window.press_target.take().is_some() {
                ctx.window.press_origin = None;
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LeftRelease);
            }
            ctx.window.mouse_down = false;
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, sx, sy) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            ctx.window.release_glass_pointer();
            ctx.handler.on_event(
                ctx.window,
                DockWindowEvent::RightClick {
                    local_x: lx,
                    local_y: ly,
                    screen_x: sx,
                    screen_y: sy,
                },
            );
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == HEARTBEAT_TIMER_ID {
                if ctx.window.drag_active {
                    // SAFETY: Read-only key state check so Escape cancels a motionless drag too.
                    let esc_down =
                        (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0;
                    if esc_down {
                        cancel_active_drag(ctx, true);
                    }
                }
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::HeartbeatTick);
            } else if wparam.0 == VISIBILITY_TIMER_ID {
                // SAFETY: One-shot: stops this window's own timer before handling it.
                let _ = unsafe { KillTimer(Some(hwnd), VISIBILITY_TIMER_ID) };
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::VisibilityWake);
            } else if wparam.0 == CLOCK_TIMER_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::ClockMinuteTick);
            } else if wparam.0 == MENUBAR_STATUS_TIMER_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::MenuBarStatusTick);
            }
            return LRESULT(0);
        }
        WM_APP_MENUBAR_EVENT => {
            let monitor_idx = (wparam.0 >> 16) & 0xFFFF;
            let ev_kind = wparam.0 & 0xFFFF;
            let lx = (lparam.0 & 0xFFFF) as i16 as f32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            match ev_kind {
                MENUBAR_EV_MOVE => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarMouseMove {
                        monitor_idx,
                        local_x: lx,
                        local_y: ly,
                    },
                ),
                MENUBAR_EV_LEAVE => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarMouseLeave { monitor_idx },
                ),
                MENUBAR_EV_CLICK => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarClick {
                        monitor_idx,
                        local_x: lx,
                        local_y: ly,
                    },
                ),
                crate::menu_bar_window::MENUBAR_EV_RIGHT_CLICK => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarRightClick {
                        monitor_idx,
                        local_x: lx,
                        local_y: ly,
                    },
                ),
                MENUBAR_EV_TICK => ctx
                    .handler
                    .on_event(ctx.window, DockWindowEvent::MenuBarTick { monitor_idx }),
                MENUBAR_EV_LIVE_FRAME => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarLiveFrame { monitor_idx },
                ),
                MENUBAR_EV_APPBAR_POSCHANGED => ctx.handler.on_event(
                    ctx.window,
                    DockWindowEvent::MenuBarAppBarPosChanged { monitor_idx },
                ),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_APP_STATUS_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::SystemStatusReady);
            return LRESULT(0);
        }
        WM_APP_TRASH_NOTIFY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::TrashNotify);
            return LRESULT(0);
        }
        WM_APP_TRASH_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::TrashReady);
            return LRESULT(0);
        }
        crate::stack_fs::WM_APP_STACK_ICON_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::StackIconReady);
            return LRESULT(0);
        }
        crate::stack_fs::WM_APP_STACK_FOLDER_PICKED => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::StackFolderPicked);
            return LRESULT(0);
        }
        crate::stack_fs::WM_APP_STACK_CHANGED => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::StackChanged);
            return LRESULT(0);
        }
        WM_APP_MENUBAR_SET_ACTIVE => {
            let monitor_idx = wparam.0;
            let active = decode_top_bar_item(lparam.0);
            ctx.handler.on_event(
                ctx.window,
                DockWindowEvent::MenuBarSetActive {
                    monitor_idx,
                    active,
                },
            );
            return LRESULT(0);
        }
        WM_APP_MENUBAR_SET_THEME => {
            if let Some(mode) = decode_theme_mode(wparam.0) {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::MenuBarSetTheme { mode });
            }
            return LRESULT(0);
        }
        crate::menu_bar_controller::WM_APP_MENUBAR_TRAY_SYNC => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MenuBarTraySync);
            return LRESULT(0);
        }
        crate::system_tray::WM_APP_TRAY_READY => {
            ctx.handler.on_event(ctx.window, DockWindowEvent::TrayReady);
            return LRESULT(0);
        }
        WM_APP_ANIM_VSYNC => {
            ctx.window.vsync_pacer.clear_pending();
            let glass_moved = ctx
                .window
                .gpu_glass
                .as_mut()
                .is_some_and(|glass| glass.advance_interaction());
            if ctx.window.scene_animating {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::AnimationTick);
            } else if glass_moved && let Some(glass) = &mut ctx.window.gpu_glass {
                let _ = glass.present_interaction();
            }
            ctx.window.refresh_pacer();
            return LRESULT(0);
        }
        crate::dock_edge::WM_APP_DOCK_EDGE => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::EdgeHover(wparam.0 != 0));
            return LRESULT(0);
        }
        crate::dock_edge::WM_APP_DOCK_COVER => {
            crate::dock_edge::CoverWatch::take_pending();
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowsMoved);
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::LiveFrameReady);
            return LRESULT(0);
        }
        WM_APP_WINDOWS_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowsReady);
            return LRESULT(0);
        }
        WM_APP_ICON_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::IconsReady);
            return LRESULT(0);
        }
        WM_APP_WINDOW_MOVESIZE_START => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowMoveSizeStart(lparam.0));
            return LRESULT(0);
        }
        WM_APP_WINDOW_MOVESIZE_END => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowMoveSizeEnd(lparam.0));
            return LRESULT(0);
        }
        WM_APP_WINDOW_SHOWN => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowShown(lparam.0));
            return LRESULT(0);
        }
        WM_APP_DOCK_IPC => {
            if let Some(glass) = &mut ctx.window.gpu_glass
                && glass.follow_launcher()
            {
                // Shown now: it may be the last of it, with no frame to come.
                let _ = glass.present_interaction();
                ctx.window.refresh_pacer();
            }
            ctx.handler.on_event(ctx.window, DockWindowEvent::IpcWake);
            return LRESULT(0);
        }
        WM_SYSCOLORCHANGE => {
            if hwnd == ctx.window.hwnd {
                ctx.window.refresh_wallpaper();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::SystemThemeChanged);
            }
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            if hwnd == ctx.window.hwnd {
                ctx.window.refresh_wallpaper();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::DisplayOrWallpaperChanged);
            }
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if hwnd != ctx.window.hwnd {
                return LRESULT(0);
            }
            let scope = is_relevant_setting_change(wparam, lparam);
            if !scope.wallpaper_or_color && !scope.display_or_workarea {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            if scope.wallpaper_or_color {
                ctx.window.refresh_wallpaper();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::SystemThemeChanged);
            }
            if scope.display_or_workarea {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::DisplayOrWallpaperChanged);
            }
            return LRESULT(0);
        }
        WM_APP_LAUNCHER_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LauncherKey);
            }
            return LRESULT(0);
        }
        WM_APP_FINDER_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::FinderKey);
            }
            return LRESULT(0);
        }
        WM_APP_ACTIVITY_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::ActivityKey);
            }
            return LRESULT(0);
        }
        WM_APP_CALCULATOR_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::CalculatorKey);
            }
            return LRESULT(0);
        }
        WM_APP_MISSION_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::MissionKey);
            }
            return LRESULT(0);
        }
        WM_APP_CLIPBOARD_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::ClipboardKey);
            }
            return LRESULT(0);
        }
        WM_APP_EMOJI_KEY => {
            if hwnd == ctx.window.hwnd {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::EmojiKey);
            }
            return LRESULT(0);
        }
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            if id == EMERGENCY_HOTKEY_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::EmergencyExitHotkey);
            } else if id == SPOTLIGHT_HOTKEY_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::SpotlightHotkey);
            } else if let Some(action) = tile_action_from_hotkey_id(id) {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::TilingHotkey(action));
            }
            return LRESULT(0);
        }
        WM_QUERYENDSESSION => {
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::CloseRequested);
            }
            return LRESULT(0);
        }
        WM_CLOSE | WM_DESTROY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::CloseRequested);
            return LRESULT(0);
        }
        _ => {}
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dock_menu_asked_for_behind_a_popup_opens_only_while_the_click_is_fresh() {
        let asked = Instant::now();
        let after = |ms: u64| asked + Duration::from_millis(ms);
        // The top-bar panel takes a moment to gather back: the menu still opens after it.
        assert!(context_menu_still_wanted(asked, asked));
        assert!(context_menu_still_wanted(asked, after(400)));
        assert!(context_menu_still_wanted(asked, after(1499)));
        // A popup that stayed open long after the click: no menu out of nowhere.
        assert!(!context_menu_still_wanted(asked, after(1500)));
        assert!(!context_menu_still_wanted(asked, after(10_000)));
        // A clock that reads earlier than the click still counts as at once.
        assert!(context_menu_still_wanted(after(5), asked));
    }

    #[test]
    fn a_popup_takes_the_priority_with_it() {
        // Said anywhere but in `set_popup`, the priority waited for the Dock's next event, and with
        // the Dock at rest a panel opened with a key played all its frames without it.
        let said = concat!(".popup", " = ");
        assert_eq!(include_str!("window.rs").matches(said).count(), 1);
    }

    #[test]
    fn the_dismiss_message_is_its_own() {
        // Posted to whatever popup is active: it must not mean anything else to a Mako window.
        for other in [
            WM_APP_ANIM_VSYNC,
            WM_APP_DOCK_IPC,
            WM_APP_LIVE_FRAME,
            WM_APP_ICON_READY,
            WM_APP_STATUS_READY,
            WM_APP_APPBAR_CALLBACK,
            crate::menu_bar_controller::WM_APP_MENUBAR_SET_ACTIVE,
            crate::menu_bar_controller::WM_APP_MENUBAR_SET_THEME,
        ] {
            assert_ne!(WM_APP_DISMISS_POPUP, other);
        }
    }

    #[test]
    fn dock_click_gating_emits_only_for_press_and_release_on_an_icon() {
        // Pressed on an icon: release on the same icon emits; release elsewhere cancels.
        assert_eq!(
            dock_click_outcome(Some(3), Some(3), false, false),
            ClickOutcome::Emit
        );
        assert_eq!(
            dock_click_outcome(Some(3), Some(4), false, false),
            ClickOutcome::Ignore
        );
        assert_eq!(
            dock_click_outcome(Some(3), None, false, false),
            ClickOutcome::Ignore
        );
        // Dragging an icon never emits a click even if released over the original target.
        assert_eq!(
            dock_click_outcome(Some(3), Some(3), false, true),
            ClickOutcome::Ignore
        );
        // Pressed on empty Dock space (or after a cancelled gesture) and released on an icon
        // must not launch anything.
        assert_eq!(
            dock_click_outcome(None, Some(3), false, false),
            ClickOutcome::Ignore
        );
        // Synthetic tests/posted releases still emit.
        assert_eq!(
            dock_click_outcome(None, Some(3), true, false),
            ClickOutcome::Emit
        );
        assert_eq!(
            dock_click_outcome(None, None, true, false),
            ClickOutcome::Ignore
        );
    }

    #[test]
    fn drag_threshold_distinguishes_jitter_from_intentional_drag() {
        let origin = (100.0, 50.0);
        assert!(!drag_threshold_exceeded(origin, (100.0, 50.0)));
        assert!(!drag_threshold_exceeded(origin, (103.0, 53.0)));
        assert!(drag_threshold_exceeded(
            origin,
            (100.0 + DRAG_THRESHOLD_PX, 50.0)
        ));
        assert!(drag_threshold_exceeded(
            origin,
            (100.0, 50.0 - DRAG_THRESHOLD_PX - 1.0)
        ));
    }

    #[test]
    fn setting_change_filter_routes_wallpaper_workarea_and_ignores_noise() {
        assert_eq!(
            classify_setting_change_parts(SPI_SETDESKWALLPAPER.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: false,
            }
        );
        assert_eq!(
            classify_setting_change_parts(SPI_SETDESKPATTERN.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: false,
            }
        );
        assert_eq!(
            classify_setting_change_parts(SPI_SETWORKAREA.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: false,
                display_or_workarea: true,
            }
        );
        for section in [
            "Desktop",
            "Control Panel\\Desktop",
            "Control Panel\\Colors",
            "ImmersiveColorSet",
            "WindowsThemeElement",
        ] {
            assert_eq!(
                classify_setting_change_parts(0, Some(section)),
                SettingChangeScope {
                    wallpaper_or_color: true,
                    display_or_workarea: false,
                },
                "section={section}"
            );
        }
        assert_eq!(
            classify_setting_change_parts(0, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: true,
            }
        );
        for noise in ["Environment", "intl", "Policy", "Font"] {
            assert_eq!(
                classify_setting_change_parts(0, Some(noise)),
                SettingChangeScope {
                    wallpaper_or_color: false,
                    display_or_workarea: false,
                },
                "noise={noise}"
            );
        }
    }
}
