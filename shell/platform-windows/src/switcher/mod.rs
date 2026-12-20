//! Floating Liquid Glass `Alt+Tab` Window Switcher service (macOS-style app switcher).
//!
//! Runs on a dedicated thread with its own fail-safe `WH_KEYBOARD_LL` hook, MRU window tracker,
//! pre-cached `Win32IconProvider`, and interactive `WS_EX_NOACTIVATE` Liquid Glass capsule carved
//! from the Dock's own `MenuShader` + `CaptureSource` (`WDA_NONE`, `0.00%` idle CPU/GPU).

mod key_hook;
mod render;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{
    IconBitmap, MonitorMetrics, MruWindowOrder, ScreenRect, SwitcherAppEntry, SwitcherPhase, WindowId,
    WindowInfo, WindowSwitcherState,
};
use windows::Win32::Foundation::{
    HANDLE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, WDA_NONE, WM_APP,
    WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN, WM_SETTINGCHANGE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::alerts::AlertLook;
use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::glass_menu::gpu::MenuShader;
use crate::glass_menu::HighResTimer;
use crate::icons::{WM_APP_ICON_READY, Win32IconProvider, downscale_area_premul};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::tracker::ComStaGuard;
use crate::window::DockWakeHandle;
use crate::display_clock::{DisplayClock, display_period};
use crate::dpi::pointer_monitor_metrics;
use crate::primary_monitor_metrics;

use self::key_hook::{SwitcherKeyAction, SwitcherKeyHook, set_hook_active};
use self::render::{
    SwitcherLayout, caption_bitmap, paint_switcher_overlay, switcher_drop, switcher_material,
    switcher_morph_frame,
};

const WM_SWITCHER_COMMAND: u32 = WM_APP + 70;
pub(crate) const WM_SWITCHER_KEY: u32 = WM_APP + 71;
const SPI_SETWORKAREA: usize = 0x2F;
const SWITCHER_PLAIN_BLUR: f32 = 10.0;

/// Window action emitted by the Liquid Glass Switcher for the main Dock thread to execute
/// (reusing Genie restore/minimize and smooth close animations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitcherAction {
    Activate {
        app_id: String,
        window_id: WindowId,
    },
    HideWindows {
        app_id: String,
        windows: Vec<WindowId>,
    },
    CloseWindows {
        windows: Vec<WindowId>,
    },
}

enum Command {
    Windows(Arc<Vec<WindowInfo>>),
    Look(Box<AlertLook>),
    Enabled(bool),
    /// The capture behind the glass of each display, by where the display is.
    Captures(Vec<(ScreenRect, CaptureSource)>),
    Quit,
}

/// Handle to the running `Alt+Tab` Window Switcher service thread.
pub struct WindowSwitcherService {
    commands: Sender<Command>,
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl WindowSwitcherService {
    /// Starts the dedicated switcher thread sharing the Dock's live `CaptureSource`.
    pub fn start(
        look: AlertLook,
        capture: Option<CaptureSource>,
        shell_pid: u32,
        initial_windows: Arc<Vec<WindowInfo>>,
        enabled: bool,
        action_tx: Sender<SwitcherAction>,
        dock_wake: DockWakeHandle,
    ) -> Option<Self> {
        let (commands, inbox) = mpsc::channel();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("mako-window-switcher".into())
            .spawn(move || {
                run_switcher_thread(
                    inbox,
                    look,
                    capture,
                    shell_pid,
                    initial_windows,
                    enabled,
                    action_tx,
                    dock_wake,
                    ready_tx,
                );
            })
            .ok()?;
        let window = ready.recv().ok().filter(|&raw| raw != 0)?;
        Some(Self {
            commands,
            window,
            thread: Some(thread),
        })
    }

    fn send(&self, cmd: Command) {
        if self.commands.send(cmd).is_ok() {
            // SAFETY: Thread-safe wake of our hidden service HWND.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut c_void)),
                    WM_SWITCHER_COMMAND,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    /// Feeds the latest live window snapshot to keep MRU order and icons hot.
    pub fn update_windows(&self, windows: Arc<Vec<WindowInfo>>) {
        self.send(Command::Windows(windows));
    }

    /// Updates Liquid Glass theme, accent, and language live.
    pub fn set_look(&self, look: AlertLook) {
        self.send(Command::Look(Box::new(look)));
    }

    /// The capture behind the glass of each display, by where the display is: the switcher
    /// opens on the pointer's display, carved from that display's glass.
    pub fn set_display_captures(&self, captures: Vec<(ScreenRect, CaptureSource)>) {
        self.send(Command::Captures(captures));
    }

    /// Enables or disables the `Alt+Tab` hook live.
    pub fn set_enabled(&self, enabled: bool) {
        self.send(Command::Enabled(enabled));
    }
}

impl Drop for WindowSwitcherService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            crate::msg_wait::join_answering_messages(
                thread,
                Instant::now() + Duration::from_secs(2),
            );
        }
    }
}

// ---- Thread-local message queues filled by `service_wnd_proc` & `popup_wnd_proc` -----------

#[derive(Debug, Clone, Copy)]
enum PointerEvent {
    Move(f32, f32),
    LeftDown(f32, f32),
    LeftUp(f32, f32),
    RightClick,
    Wheel(i32),
}

/// How far (DIPs) the pointer has to go before it means something: more than a mouse that is only
/// nudged, or touched to be held.
const POINTER_REACH_DIP: f32 = 4.0;

/// Where the pointer was left, while it is only lying there. The switcher opens under it, and its
/// icons move under it, and Windows reports both as the pointer moving: an app would be chosen
/// that nobody pointed at. It counts again once it has really been moved.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct PointerRest {
    at: Option<(i32, i32)>,
    /// Moved since the switcher opened: until then its buttons and wheel do nothing either.
    used: bool,
}

impl PointerRest {
    fn opened(at: (i32, i32)) -> Self {
        Self {
            at: Some(at),
            used: false,
        }
    }

    /// A key chose the app: the pointer, wherever it lies, does not take that back.
    fn rest(&mut self, at: (i32, i32)) {
        self.at = Some(at);
    }

    /// Whether `ev` is the user's doing, with the pointer at `at` (screen pixels).
    fn counts(&mut self, ev: &PointerEvent, at: (i32, i32), reach: f32) -> bool {
        if let Some((x, y)) = self.at {
            let far = ((at.0 - x) as f32).hypot((at.1 - y) as f32);
            if far >= reach {
                *self = Self {
                    at: None,
                    used: true,
                };
            }
        }
        match ev {
            PointerEvent::Move(..) => self.at.is_none(),
            _ => self.used,
        }
    }
}

/// The pointer's place on the screen.
fn pointer_at() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: Read-only cursor query into a local.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

const WAKE_DISPLAY: u32 = 1;
const WAKE_ICONS: u32 = 2;
const WAKE_LIVE_FRAME: u32 = 4;

/// The longest the switcher goes without a frame while it moves, whatever paces it.
const FRAME_STALL: Duration = Duration::from_millis(50);

thread_local! {
    static WAKE_FLAGS: Cell<u32> = const { Cell::new(0) };
    static KEY_QUEUE: RefCell<Vec<SwitcherKeyAction>> = const { RefCell::new(Vec::new()) };
    static POINTER_QUEUE: RefCell<Vec<PointerEvent>> = const { RefCell::new(Vec::new()) };
}

fn set_wake(flag: u32) {
    WAKE_FLAGS.with(|f| f.set(f.get() | flag));
}

unsafe extern "system" fn service_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SWITCHER_COMMAND => return LRESULT(0),
        WM_SWITCHER_KEY => {
            if let Some(action) = SwitcherKeyAction::from_wparam(wparam.0) {
                KEY_QUEUE.with(|q| q.borrow_mut().push(action));
            }
            return LRESULT(0);
        }
        WM_APP_ICON_READY => {
            set_wake(WAKE_ICONS);
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE => {
            set_wake(WAKE_DISPLAY);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA => {
            set_wake(WAKE_DISPLAY);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard default processing for hidden service window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_APP_LIVE_FRAME => {
            set_wake(WAKE_LIVE_FRAME);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::Move(x, y)));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::LeftDown(x, y)));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::LeftUp(x, y)));
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::RightClick));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let step = if delta > 0 { -1 } else { 1 };
            POINTER_QUEUE.with(|q| q.borrow_mut().push(PointerEvent::Wheel(step)));
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Standard default processing for switcher overlay window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_classes() {
    static REG: OnceLock<()> = OnceLock::new();
    REG.get_or_init(|| {
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let classes: [(PCWSTR, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT); 2] =
            [
                (w!("MakoSwitcherService"), service_wnd_proc),
                (w!("MakoSwitcherPopup"), popup_wnd_proc),
            ];
        for (name, proc_fn) in classes {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_fn),
                hInstance: module.into(),
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            let _ = unsafe { RegisterClassExW(&wc) };
        }
    });
}

fn create_service_window() -> Option<HWND> {
    ensure_classes();
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    // SAFETY: Hidden tool window owned by the switcher thread.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("MakoSwitcherService"),
            w!("Mako Window Switcher Service"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()
    }
}

enum SwitcherGlass {
    Shader(Box<MenuShader>),
    Plain(HostBackdrop),
}

struct OwnedSwitcherHwnd(HWND);

impl Drop for OwnedSwitcherHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

struct SwitcherWindow {
    hwnd: HWND,
    glass: SwitcherGlass,
    layout: SwitcherLayout,
    overlay: Vec<u32>,
    mask: Vec<u32>,
    /// Each app's icon at the exact size it is drawn at, area-filtered once (with the
    /// generation of the cached icon it was made from): drawn 1:1 at rest, so it stays crisp.
    crisp_icons: HashMap<String, (u64, IconBitmap)>,
    /// The name under the panel, drawn once when it changes (with the text it was drawn from).
    caption: Option<(String, IconBitmap)>,
    /// This display's own refresh, where DWM's clock is another display's (`DisplayClock`).
    clock: Option<DisplayClock>,
    shown: bool,
    // Dropped LAST so `SwitcherGlass` releases its DirectComposition target before `DestroyWindow`.
    _owned_hwnd: OwnedSwitcherHwnd,
}

impl SwitcherWindow {
    fn create(
        layout: SwitcherLayout,
        dcomp: Option<&DCompContext>,
        capture: Option<&CaptureSource>,
        look: &AlertLook,
    ) -> Option<Self> {
        ensure_classes();
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        let r = layout.win_rect;
        // SAFETY: Interactive topmost popup that never steals focus while Alt is held.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                w!("MakoSwitcherPopup"),
                w!("Mako Window Switcher"),
                WS_POPUP,
                r.x,
                r.y,
                r.width,
                r.height,
                None,
                None,
                Some(module.into()),
                None,
            )
            .ok()?
        };
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };

        let shader_glass = dcomp
            .zip(capture)
            .filter(|(_, cap)| cap.uses_dwm_visual() && set_excluded_from_live_preview(hwnd, true))
            .and_then(|(ctx, cap)| match MenuShader::new(ctx, hwnd, r, Some(cap)) {
                Ok(shader) => {
                    if let Some(ready) = shader.waitable_handle() {
                        let _ = unsafe { WaitForSingleObject(ready, 100) };
                    }
                    Some(SwitcherGlass::Shader(Box::new(shader)))
                }
                Err(err) => {
                    crate::shell_diag(&format!("switcher: glass shader: {err}"));
                    set_excluded_from_live_preview(hwnd, false);
                    None
                }
            });
        crate::shell_diag(&format!(
            "switcher: glass at {r:?}: shader={} dcomp={} capture={} dwm_visual={}",
            shader_glass.is_some(),
            dcomp.is_some(),
            capture.is_some(),
            capture.is_some_and(CaptureSource::uses_dwm_visual),
        ));

        let glass = shader_glass.or_else(|| {
            let ctx = dcomp?;
            let dxgi = ctx.dxgi_device().ok()?;
            let theme = &look.theme;
            let tint = if theme.mode.is_dark() {
                [0.105, 0.112, 0.132, 0.56]
            } else {
                [0.97, 0.982, 0.996, 0.68]
            };
            let (tint, tone_curve) = MenuPalette::for_dock_theme(theme).plain(theme, tint);
            HostBackdrop::new_menu(
                hwnd,
                r,
                &dxgi,
                theme.mode,
                tint,
                theme.glass.blurred(theme.mode, SWITCHER_PLAIN_BLUR),
                theme.glass.saturation_boost,
                tone_curve,
            )
            .ok()
            .map(SwitcherGlass::Plain)
        });

        let Some(glass) = glass else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };

        let len = (r.width.max(1) as usize) * (r.height.max(1) as usize);
        let mask = match glass {
            SwitcherGlass::Plain(_) => vec![0u32; len],
            SwitcherGlass::Shader(_) => Vec::new(),
        };
        Some(Self {
            hwnd,
            glass,
            layout,
            overlay: vec![0u32; len],
            mask,
            crisp_icons: HashMap::new(),
            caption: None,
            clock: DisplayClock::of(r),
            shown: false,
            _owned_hwnd: OwnedSwitcherHwnd(hwnd),
        })
    }

    /// What a frame waits for while the switcher moves, as the panels' frames do: this display's
    /// next refresh where it has a clock of its own, else the swap chain taking a frame. A timer
    /// is not in step with either, and a motion drawn on one goes in fits and starts.
    fn frame_handle(&self) -> Option<HANDLE> {
        if !self.shown {
            return None;
        }
        if let Some(clock) = &self.clock {
            clock.arm();
            return Some(clock.handle());
        }
        match &self.glass {
            SwitcherGlass::Shader(shader) => shader.waitable_handle(),
            SwitcherGlass::Plain(_) => None,
        }
    }

    fn show(&mut self) {
        if !self.shown {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
        }
    }

    fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
            self.set_seen(false);
        }
    }

    fn set_seen(&self, seen: bool) {
        if let SwitcherGlass::Shader(shader) = &self.glass {
            shader.set_seen(seen);
        }
    }

    fn present(
        &mut self,
        state: &WindowSwitcherState,
        icons: &Win32IconProvider,
        look: &AlertLook,
        vsync: bool,
    ) {
        let opacity = state.opacity();
        let morph = switcher_morph_frame(&self.layout, state.pour(), opacity);
        let dark = look.theme.mode.is_dark();
        // Resized only when an app's icon arrives or changes, never per frame.
        let side = self.layout.icon_size.round().max(1.0) as u32;
        for entry in state.entries() {
            if let Some((icon, generation)) = icons.get_cached_with_gen(&entry.app_id)
                && self.crisp_icons.get(&entry.app_id).map(|(made, _)| *made) != Some(generation)
            {
                // Those of apps that are gone go with the next one that comes.
                self.crisp_icons.retain(|app, _| state.entries().iter().any(|e| e.app_id == *app));
                self.crisp_icons.insert(
                    entry.app_id.clone(),
                    (generation, downscale_area_premul(icon.clone(), side)),
                );
            }
        }
        let (name, name_alpha) = state.caption();
        if name_alpha > 0.0 && self.caption.as_ref().is_none_or(|(drawn, _)| drawn != name) {
            self.caption = Some((name.to_owned(), caption_bitmap(&self.layout, name)));
        }
        let crisp = &self.crisp_icons;
        paint_switcher_overlay(
            &mut self.overlay,
            &self.layout,
            state,
            |entry| crisp.get(&entry.app_id).map(|(_, icon)| icon),
            self.caption.as_ref().map(|(_, drawn)| drawn),
            dark,
            matches!(self.glass, SwitcherGlass::Plain(_)),
        );

        match &mut self.glass {
            SwitcherGlass::Shader(shader) => {
                let drop = switcher_drop(&self.layout, state);
                let material = switcher_material(&morph, drop, &self.layout, &look.theme);
                let _ = shader.present(Some(&self.overlay), material, vsync);
            }
            SwitcherGlass::Plain(plain) => {
                let bw = self.layout.win_rect.width as usize;
                let bh = self.layout.win_rect.height as usize;
                let cx = morph.body.center.x;
                let cy = morph.body.center.y;
                let hw = morph.body.half_size.x;
                let hh = morph.body.half_size.y;
                let rad = morph.body.corner_radius.min(hw).min(hh);
                let tint = if dark {
                    (28u32, 32u32, 42u32, (0.76 * opacity * 255.0) as u32)
                } else {
                    (246u32, 248u32, 252u32, (0.86 * opacity * 255.0) as u32)
                };
                self.mask.fill(0);
                for py in 0..bh {
                    let dy = py as f32 + 0.5 - cy;
                    for px in 0..bw {
                        let dx = px as f32 + 0.5 - cx;
                        let d = crate::menu_bar_icons::sd_rounded_box(dx, dy, hw, hh, rad);
                        let cov = (0.5 - d).clamp(0.0, 1.0);
                        if cov > 0.004 {
                            let a = ((tint.3 as f32 * cov).round() as u32).min(255);
                            let r = (tint.0 * a) / 255;
                            let g = (tint.1 * a) / 255;
                            let b = (tint.2 * a) / 255;
                            self.mask[py * bw + px] = (a << 24) | (r << 16) | (g << 8) | b;
                        }
                    }
                }
                let _ = plain.present(self.layout.win_rect, &self.overlay, &self.mask);
            }
        }
    }

    fn present_live_backdrop(&mut self) {
        if self.shown
            && let SwitcherGlass::Shader(shader) = &mut self.glass
        {
            let _ = shader.present_backdrop();
        }
    }
}

impl Drop for SwitcherWindow {
    fn drop(&mut self) {
        self.hide();
    }
}

struct SwitcherRuntime {
    service_hwnd: HWND,
    shell_pid: u32,
    look: AlertLook,
    enabled: bool,
    capture: Option<CaptureSource>,
    /// The capture of each display (`WindowSwitcherService::set_display_captures`).
    display_captures: Vec<(ScreenRect, CaptureSource)>,
    /// The display the switcher opens on: the pointer's when it opened.
    monitor: MonitorMetrics,
    /// That display's refresh period, which paces the switcher's frames.
    period: Duration,
    dcomp: Option<DCompContext>,
    key_hook: Option<SwitcherKeyHook>,
    icons: Win32IconProvider,
    mru: MruWindowOrder,
    cached_entries: Vec<SwitcherAppEntry>,
    state: WindowSwitcherState,
    window: Option<SwitcherWindow>,
    action_tx: Sender<SwitcherAction>,
    dock_wake: DockWakeHandle,
    dirty: bool,
    pointer: PointerRest,
    /// Slot pressed on `WM_LBUTTONDOWN` so clicks confirm only on matching `WM_LBUTTONUP`.
    pressed_slot: Option<usize>,
    /// The last `tick` put the window on screen: its motion starts counting from there.
    opened: bool,
}

impl SwitcherRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        service_hwnd: HWND,
        look: AlertLook,
        capture: Option<CaptureSource>,
        shell_pid: u32,
        initial_windows: Arc<Vec<WindowInfo>>,
        enabled: bool,
        action_tx: Sender<SwitcherAction>,
        dock_wake: DockWakeHandle,
    ) -> Self {
        let dcomp = DCompContext::new();
        let mut icons = Win32IconProvider::new();
        icons.attach_async_loader(service_hwnd);
        let key_hook = if enabled {
            SwitcherKeyHook::install(service_hwnd)
        } else {
            None
        };
        let mut rt = Self {
            service_hwnd,
            shell_pid,
            look,
            enabled,
            capture,
            display_captures: Vec::new(),
            monitor: primary_monitor_metrics(),
            period: display_period(primary_monitor_metrics().screen_rect),
            dcomp,
            key_hook,
            icons,
            mru: MruWindowOrder::new(),
            cached_entries: Vec::new(),
            state: WindowSwitcherState::new(),
            window: None,
            action_tx,
            dock_wake,
            dirty: false,
            pointer: PointerRest::default(),
            pressed_slot: None,
            opened: false,
        };
        rt.update_windows(&initial_windows);
        rt
    }

    fn emit_action(&self, action: SwitcherAction) {
        if self.action_tx.send(action).is_ok() {
            self.dock_wake.wake();
        }
    }

    fn update_windows(&mut self, windows: &[WindowInfo]) {
        self.cached_entries = self.mru.sync_and_build(windows, self.shell_pid);
        let active_keys: Vec<String> = self
            .cached_entries
            .iter()
            .map(|entry| {
                self.icons.ensure_icon_async(
                    &entry.app_id,
                    &entry.exec_path,
                    Some(entry.primary_window),
                    96,
                )
            })
            .collect();
        self.icons.retain_keys(&active_keys);
    }

    /// Promotes whichever app currently owns `GetForegroundWindow()` to MRU index 0 right before
    /// opening, so rapid `Alt+Tab` presses right after switching windows never lag behind async sync.
    fn promote_live_foreground(&mut self) {
        // SAFETY: Read-only foreground HWND query.
        let fg_hwnd = unsafe { GetForegroundWindow() };
        if fg_hwnd.is_invalid() {
            return;
        }
        let fg_id = WindowId(fg_hwnd.0 as u64);
        if let Some(pos) = self
            .cached_entries
            .iter()
            .position(|e| e.windows.contains(&fg_id))
            && pos > 0
        {
            let primary = self.cached_entries[pos].primary_window;
            let fg_topmost = crate::z_order::is_topmost(fg_hwnd);
            let primary_topmost =
                crate::z_order::is_topmost(HWND(primary.0 as usize as *mut c_void));
            if !should_promote_live_foreground(fg_id, primary, fg_topmost, primary_topmost) {
                return;
            }
            let entry = self.cached_entries.remove(pos);
            self.cached_entries.insert(0, entry);
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            if self.key_hook.is_none() {
                self.key_hook = SwitcherKeyHook::install(self.service_hwnd);
            }
        } else {
            self.key_hook = None;
            set_hook_active(false);
            self.state.reset_hidden();
            if let Some(win) = &mut self.window {
                win.hide();
            }
        }
    }

    fn handle_key(&mut self, action: SwitcherKeyAction) {
        if !self.enabled {
            set_hook_active(false);
            return;
        }
        self.pointer.rest(pointer_at());
        match action {
            SwitcherKeyAction::OpenForward | SwitcherKeyAction::OpenReverse => {
                self.promote_live_foreground();
                if self.cached_entries.is_empty() {
                    set_hook_active(false);
                    return;
                }
                let reverse = action == SwitcherKeyAction::OpenReverse;
                // On the display the pointer is on, wherever the window in front is.
                self.monitor = pointer_monitor_metrics();
                self.period = display_period(self.monitor.screen_rect);
                let layout = SwitcherLayout::for_monitor(self.monitor, self.cached_entries.len());
                self.state.set_visible_slots(layout.visible_slots);
                if self.state.open(self.cached_entries.clone(), reverse) {
                    self.pointer = PointerRest::opened(pointer_at());
                    self.pressed_slot = None;
                    set_hook_active(true);
                    self.dirty = true;
                } else {
                    set_hook_active(false);
                }
            }
            SwitcherKeyAction::Next => {
                self.state.step_selection(1);
                self.dirty = true;
            }
            SwitcherKeyAction::Prev => {
                self.state.step_selection(-1);
                self.dirty = true;
            }
            SwitcherKeyAction::CloseSelected => {
                if let Some(removed) = self.state.remove_selected() {
                    self.emit_action(SwitcherAction::CloseWindows {
                        windows: removed.windows,
                    });
                    if !self.state.is_interactive() {
                        set_hook_active(false);
                    }
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::HideSelected => {
                if let Some(hidden) = self.state.mark_selected_minimized() {
                    self.emit_action(SwitcherAction::HideWindows {
                        app_id: hidden.app_id,
                        windows: hidden.windows,
                    });
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::Commit => {
                set_hook_active(false);
                if let Some(chosen) = self.state.commit() {
                    // Off the screen before the window comes forward: its animation starts from
                    // a picture of the screen, which must not have the switcher in it.
                    if let Some(win) = &mut self.window {
                        win.hide();
                        // SAFETY: Waits for the compositor to show the screen without it.
                        let _ = unsafe { DwmFlush() };
                    }
                    self.emit_action(SwitcherAction::Activate {
                        app_id: chosen.app_id,
                        window_id: chosen.primary_window,
                    });
                    self.dirty = true;
                }
            }
            SwitcherKeyAction::Cancel => {
                set_hook_active(false);
                self.state.cancel();
                self.dirty = true;
            }
        }
    }

    fn handle_pointer(&mut self, ev: PointerEvent) {
        if !self.state.is_interactive() {
            return;
        }
        let Some(layout) = self.window.as_ref().map(|w| w.layout) else {
            return;
        };
        let reach = POINTER_REACH_DIP * layout.scale;
        if !self.pointer.counts(&ev, pointer_at(), reach) {
            return;
        }
        match ev {
            PointerEvent::Move(lx, ly) => {
                // The drop goes with the pointer: letting go of Alt opens the app it is over.
                if let Some(idx) = layout.hit_test_slot(
                    lx,
                    ly,
                    self.state.entries().len(),
                    self.state.scroll_slot(),
                ) && idx != self.state.selected_index()
                {
                    self.state.select_index(idx);
                    self.dirty = true;
                }
            }
            PointerEvent::LeftDown(lx, ly) => {
                if let Some(idx) = layout.hit_test_slot(
                    lx,
                    ly,
                    self.state.entries().len(),
                    self.state.scroll_slot(),
                ) {
                    self.pressed_slot = Some(idx);
                    self.state.select_index(idx);
                    self.dirty = true;
                } else {
                    self.pressed_slot = None;
                    self.handle_key(SwitcherKeyAction::Cancel);
                }
            }
            PointerEvent::LeftUp(lx, ly) => {
                let Some(pressed) = self.pressed_slot.take() else {
                    return;
                };
                if layout.hit_test_slot(
                    lx,
                    ly,
                    self.state.entries().len(),
                    self.state.scroll_slot(),
                ) == Some(pressed)
                {
                    self.state.select_index(pressed);
                    self.handle_key(SwitcherKeyAction::Commit);
                }
            }
            PointerEvent::RightClick => {
                self.handle_key(SwitcherKeyAction::Cancel);
            }
            PointerEvent::Wheel(step) => {
                self.state.step_selection(step);
                self.dirty = true;
            }
        }
    }

    fn ensure_window(&mut self) -> Option<&mut SwitcherWindow> {
        let count = self.state.entries().len().max(1);
        let layout = SwitcherLayout::for_monitor(self.monitor, count);
        self.state.set_visible_slots(layout.visible_slots);
        let needs_new = self.window.as_ref().is_none_or(|w| w.layout != layout);
        if needs_new {
            // The old window goes first: its glass lets go of the capture it was carved from.
            self.window = None;
            let screen = self.monitor.screen_rect;
            let capture = self
                .display_captures
                .iter()
                .find(|(at, _)| *at == screen)
                .map(|(_, capture)| capture)
                .or(self.capture.as_ref());
            self.window =
                SwitcherWindow::create(layout, self.dcomp.as_ref(), capture, &self.look);
        }
        self.window.as_mut()
    }

    fn tick(&mut self, dt: f32) {
        let stepped = if self.state.is_animating() {
            self.state.step(dt)
        } else {
            false
        };
        if !stepped && !self.dirty {
            return;
        }
        self.dirty = false;

        if self.state.phase() == SwitcherPhase::Hidden {
            set_hook_active(false);
            if let Some(win) = &mut self.window {
                win.hide();
            }
            return;
        }

        let look = self.look.clone();
        let vsync = self.state.is_animating();
        // Rebuild/resize window if entry count changed (e.g. pressing Q to close an app).
        let _ = self.ensure_window();
        if let Some(win) = &mut self.window {
            // Drawn before it is shown: the window never appears with the frame it was hidden
            // with (the whole pill it last closed as) under the droplet it opens as.
            let opening = !win.shown;
            if opening {
                win.set_seen(true);
            }
            win.present(&self.state, &self.icons, &look, vsync);
            win.show();
            self.opened = opening;
        }
    }

    fn shut_down(&mut self) {
        set_hook_active(false);
        self.key_hook = None;
        self.window = None;
    }
}

/// Whether focusing `fg_id` should promote its application to MRU index 0 before opening Alt+Tab.
///
/// A floating topmost overlay (such as Picture-in-Picture) does not represent the app's regular
/// main window already being active in front.
fn should_promote_live_foreground(
    fg_id: WindowId,
    primary_window: WindowId,
    fg_topmost: bool,
    primary_topmost: bool,
) -> bool {
    fg_id == primary_window || !fg_topmost || primary_topmost
}

/// How long a frame of motion lasts: whole refreshes, not the time since the last one was drawn.
/// The thread wakes a little early or late for each refresh, and a motion stepped by that uneven
/// time moves unevenly on a screen that shows its frames evenly. `carry` keeps what was rounded
/// off, so a missed refresh is made up for and the motion keeps its length.
fn refresh_dt(elapsed: f32, period: f32, carry: &mut f32) -> f32 {
    let due = elapsed + *carry;
    let dt = (due / period).round().max(1.0) * period;
    *carry = (due - dt).clamp(-0.5 * period, 0.5 * period);
    dt.min(0.05)
}

/// What paces the switcher's frames, next to the input its thread waits for.
struct FrameWait {
    timer: Option<HighResTimer>,
    /// The timer, while it is set for the next frame. Input that comes before it leaves it as it
    /// is: set again each time the mouse moves, it would never go off.
    set: Option<HANDLE>,
}

impl FrameWait {
    fn new() -> Self {
        Self {
            timer: HighResTimer::new(),
            set: None,
        }
    }

    /// Waits for input or, while it is `animating`, for the next frame: for `paced`
    /// (`SwitcherWindow::frame_handle`), or for a timer of one `period` where there is neither a
    /// swap chain nor a clock to wait for. Returns whether a frame is due.
    fn wait(&mut self, animating: bool, paced: Option<HANDLE>, period: Duration) -> bool {
        let frame = if !animating {
            None
        } else if paced.is_some() {
            paced
        } else {
            if self.set.is_none() {
                self.set = self.timer.as_ref().and_then(|timer| timer.arm(period));
            }
            self.set
        };
        let handles: Vec<HANDLE> = frame.into_iter().collect();
        let timeout = match (animating, handles.is_empty()) {
            (false, _) => INFINITE,
            (true, true) => period.as_millis().max(1) as u32,
            (true, false) => FRAME_STALL.as_millis() as u32,
        };
        // SAFETY: Parks at 0.00% CPU when hidden or settled; wakes immediately on Alt+Tab or mouse.
        let woke = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        // Input alone wakes the loop without drawing: a frame drawn between two refreshes takes
        // the next one's place, and the motion skips. But with both there Windows names only the
        // input, so the frame is asked for by itself.
        let due = !animating
            || woke == WAIT_OBJECT_0
            || woke == WAIT_TIMEOUT
            // SAFETY: A live handle (`paced`, or this timer), looked at without waiting.
            || frame.is_none_or(|frame| unsafe { WaitForSingleObject(frame, 0) } == WAIT_OBJECT_0);
        if due {
            self.set = None;
        }
        due
    }
}

#[allow(clippy::too_many_arguments)]
fn run_switcher_thread(
    commands: Receiver<Command>,
    look: AlertLook,
    capture: Option<CaptureSource>,
    shell_pid: u32,
    initial_windows: Arc<Vec<WindowInfo>>,
    enabled: bool,
    action_tx: Sender<SwitcherAction>,
    dock_wake: DockWakeHandle,
    ready: mpsc::SyncSender<isize>,
) {
    let _com = ComStaGuard::init();
    let Some(service_hwnd) = create_service_window() else {
        let _ = ready.send(0);
        return;
    };
    let _ = ready.send(service_hwnd.0 as isize);

    let mut rt = SwitcherRuntime::new(
        service_hwnd,
        look,
        capture,
        shell_pid,
        initial_windows,
        enabled,
        action_tx,
        dock_wake,
    );
    run_switcher_loop(&mut rt, &commands);
}

/// Runs the switcher until it is told to quit.
fn run_switcher_loop(rt: &mut SwitcherRuntime, commands: &Receiver<Command>) {
    let service_hwnd = rt.service_hwnd;
    let mut frames = FrameWait::new();
    let mut last = Instant::now();
    let mut carry = 0.0;

    loop {
        let animating = rt.state.is_animating() || rt.dirty;
        // A frame for each refresh of the display it is on, and never longer than `FRAME_STALL`
        // without one.
        let paced = if animating {
            rt.window.as_ref().and_then(SwitcherWindow::frame_handle)
        } else {
            None
        };
        let frame_due =
            frames.wait(animating, paced, rt.period) || last.elapsed() >= FRAME_STALL;

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                rt.shut_down();
                let _ = unsafe { DestroyWindow(service_hwnd) };
                return;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        while let Ok(cmd) = commands.try_recv() {
            match cmd {
                Command::Windows(wins) => rt.update_windows(&wins),
                Command::Look(new_look) => {
                    rt.look = *new_look;
                    if rt.state.is_visible() {
                        rt.dirty = true;
                    }
                }
                Command::Enabled(on) => rt.set_enabled(on),
                Command::Captures(captures) => {
                    rt.display_captures = captures;
                    // Carved again from the new captures the next time it opens.
                    if !rt.state.is_visible() {
                        rt.window = None;
                    }
                }
                Command::Quit => {
                    rt.shut_down();
                    let _ = unsafe { DestroyWindow(service_hwnd) };
                    return;
                }
            }
        }

        // The pointer first: letting go of Alt opens the app it has just reached.
        let pointers = POINTER_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for ev in pointers {
            rt.handle_pointer(ev);
        }

        let keys = KEY_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()));
        for action in keys {
            rt.handle_key(action);
        }

        let woken = WAKE_FLAGS.with(|f| f.replace(0));
        if woken & WAKE_ICONS != 0 {
            let active_keys: Vec<String> = rt
                .cached_entries
                .iter()
                .map(|e| e.app_id.clone())
                .collect();
            if rt.icons.drain_ready(&active_keys) && rt.state.is_visible() {
                rt.dirty = true;
            }
        }
        if woken & WAKE_DISPLAY != 0 {
            rt.window = None;
            if rt.state.is_visible() {
                rt.dirty = true;
            }
        }
        // While it moves, each of its frames already shows what is behind it now: one more
        // present for that alone would take a frame's place.
        if woken & WAKE_LIVE_FRAME != 0
            && !rt.state.is_animating()
            && !rt.dirty
            && let Some(win) = &mut rt.window
        {
            win.present_live_backdrop();
        }
        if !frame_due {
            continue;
        }

        let now = Instant::now();
        let dt = if animating {
            let period = rt.period.as_secs_f32().max(0.001);
            refresh_dt(now.duration_since(last).as_secs_f32(), period, &mut carry)
        } else {
            carry = 0.0;
            rt.period.as_secs_f32()
        };
        last = now;
        rt.tick(dt);
        if std::mem::take(&mut rt.opened) {
            // Making and showing the window is not part of its motion, which starts now.
            last = Instant::now();
            carry = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameWait, PointerEvent, PointerRest, refresh_dt, should_promote_live_foreground};
    use shell_core::WindowId;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        MSG, PM_REMOVE, PeekMessageW, PostThreadMessageW, WM_APP,
    };

    /// Turns of the switcher's loop until a frame is due, with input waiting at each of them, as
    /// a moving mouse has it. `None` when none is in half a second.
    fn turns_until_a_frame(frames: &mut FrameWait, paced: Option<super::HANDLE>) -> Option<u32> {
        let start = Instant::now();
        let mut turns = 0;
        let mut msg = MSG::default();
        while start.elapsed() < Duration::from_millis(500) {
            turns += 1;
            // SAFETY: This thread's own queue, emptied again at every turn.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE);
                let _ = PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0));
            }
            if frames.wait(true, paced, Duration::from_millis(8)) {
                return Some(turns);
            }
        }
        None
    }

    #[test]
    fn a_mouse_that_never_stops_holds_no_frame_back() {
        // The timer's frame comes however often the mouse wakes the loop before it.
        let mut frames = FrameWait::new();
        for _ in 0..3 {
            let start = Instant::now();
            let turns = turns_until_a_frame(&mut frames, None);
            assert!(turns.is_some(), "the mouse put the frame off each time it moved");
            assert!(start.elapsed() >= Duration::from_millis(7), "drawn for the mouse alone");
        }
        // So does the display's own: due at the same time as input, it is not passed over.
        let refresh = crate::dwm_capture::WakeEvent::new().unwrap();
        refresh.signal();
        assert_eq!(turns_until_a_frame(&mut frames, Some(refresh.handle())), Some(1));
    }

    #[test]
    fn focusing_a_topmost_overlay_does_not_promote_an_app_with_a_regular_primary_window() {
        let pip = WindowId(10);
        let main = WindowId(11);
        // PiP focused while the app's primary window is non-topmost: do not treat app as active.
        assert!(!should_promote_live_foreground(pip, main, true, false));
        // Focusing the primary window itself (normal or solo always-on-top) promotes as usual.
        assert!(should_promote_live_foreground(main, main, false, false));
        assert!(should_promote_live_foreground(pip, pip, true, true));
        // Focusing another non-topmost window of the same app promotes as usual.
        assert!(should_promote_live_foreground(WindowId(12), main, false, false));
    }

    #[test]
    fn the_pointer_does_nothing_until_it_is_moved_and_leaves_the_keys_choice_alone() {
        let moved = PointerEvent::Move(0.0, 0.0);
        let click = PointerEvent::LeftDown(0.0, 0.0);
        let wheel = PointerEvent::Wheel(1);
        let mut pointer = PointerRest::opened((500, 400));
        // Opened under it: reported as moving without moving, or only nudged.
        for at in [(500, 400), (502, 401), (498, 399)] {
            for ev in [&moved, &click, &wheel] {
                assert!(!pointer.counts(ev, at, 4.0));
            }
        }
        // Moved for real: it points, clicks and scrolls, by however little it goes on.
        assert!(pointer.counts(&moved, (505, 400), 4.0));
        assert!(pointer.counts(&moved, (504, 400), 4.0));
        assert!(pointer.counts(&click, (504, 400), 4.0));
        // Tab chose another app: icons moving under it change nothing, but a click still counts.
        pointer.rest((504, 400));
        assert!(!pointer.counts(&moved, (504, 400), 4.0));
        assert!(pointer.counts(&click, (504, 400), 4.0));
        assert!(pointer.counts(&moved, (512, 400), 4.0));
        // Opened again, it waits again.
        pointer = PointerRest::opened((512, 400));
        assert!(!pointer.counts(&click, (512, 400), 4.0));
    }

    #[test]
    fn a_motion_steps_by_whole_refreshes_however_unevenly_its_thread_wakes() {
        let period = 1.0 / 120.0;
        let mut carry = 0.0;
        // Awake up to 3 ms early or late, as one evenly spaced frame follows another.
        let wakes = [0.0, 2.1, -1.4, 3.0, -0.6, 1.2, -2.8, 0.3, 0.0];
        for pair in wakes.windows(2) {
            let elapsed = period + (pair[1] - pair[0]) * 0.001;
            assert!((refresh_dt(elapsed, period, &mut carry) - period).abs() < 1e-6);
        }
        // A refresh missed is made up for at once, and a long stall is never a jump.
        assert!((refresh_dt(2.0 * period, period, &mut carry) - 2.0 * period).abs() < 1e-6);
        assert_eq!(refresh_dt(1.0, period, &mut carry), 0.05);
    }
}
